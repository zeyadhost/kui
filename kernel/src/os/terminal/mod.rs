//! Desktop end of the canonical TTY. The trusted boot shell is the only
//! client allowed to submit launch requests. Never interpret child output.
use crate::task::sched::tty::{self, protocol::*};
use crate::{
    drivers::{data::Volume, ps2::KeyEvent},
    gfx::{typography::TextFace, Framebuffer, Rect},
    task,
    ui::text_edit::{paint_field, TextEdit},
};
use alloc::{
    collections::{BTreeMap, VecDeque},
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

type Disk = Result<&'static Volume, &'static str>;
const BUILTINS: &[&str] = &[
    "help", "clear", "pwd", "cd", "ls", "ps", "jobs", "fg", "kill", "status", "history", "exit",
];
use crate::task::PROGRAMS;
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
    output: Option<String>,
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
    tmp: BTreeMap<String, Vec<u8>>,
    status: u8,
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
            tmp: BTreeMap::new(),
            status: 0,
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
        for &(err, b) in bytes {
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
        if let Some((op, payload)) = tty::request(shell) {
            self.status = 0;
            if let Err(e) = self.service(op, &payload, disk) {
                self.print(ERROR, e);
                self.status = 1;
            }
            if self.foreground().is_none() {
                tty::reply(shell, self.status)
            }
        }

        for i in (0..self.jobs.len()).rev() {
            for j in 0..self.jobs[i].pids.len() {
                let pid = self.jobs[i].pids[j];
                bytes.clear();
                let reading = tty::drain(pid, self.size, &mut bytes);
                if reading && !self.jobs[i].background {
                    self.reader = Some(pid)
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
            let mut status = 0;
            let mut bytes = Vec::new();
            for result in job.results.into_iter().flatten() {
                if result.status != 0 {
                    status = result.status;
                }
                if result.overflow {
                    self.print(ERROR, "Output limit exceeded");
                }
                self.print(ERROR, &String::from_utf8_lossy(&result.err));
                bytes = result.out;
            }
            if let Some(path) = job.output {
                if status == 0 {
                    self.tmp.insert(path, bytes);
                }
            }
            if !job.partial.is_empty() {
                self.print(NORMAL, &job.partial);
            }
            if !job.background {
                self.status = status;
                self.reader = None;
                tty::reply(shell, status);
            }
            if job.background || status != 0 {
                self.print(
                    if status == 0 { DIM } else { ERROR },
                    &format!("[{}] exit {}  {}", job.pids[0], status, job.line),
                );
            }
        }
        self.scratch = bytes;
        false
    }
    fn list(&self, dir: &str, disk: Disk) -> Result<Vec<String>, &'static str> {
        Ok(match dir {
            "/" => vec!["bin/".into(), "data/".into(), "tmp/".into()],
            "/bin" => PROGRAMS
                .iter()
                .filter(|(_, asset)| crate::boot_asset(asset).is_some())
                .map(|(n, _)| n.to_string())
                .collect(),
            "/data" => disk?.entries().map(String::from).collect(),
            "/tmp" => self.tmp.keys().map(|s| s[5..].to_string()).collect(),
            _ => return Err("No such directory"),
        })
    }
    fn read(&self, path: &str, disk: Disk) -> Result<Vec<u8>, &'static str> {
        if path.starts_with("/tmp/") {
            return self
                .tmp
                .get(path)
                .cloned()
                .ok_or("Temporary file not found");
        }
        Ok(disk?.grant(path)?.bytes.to_vec())
    }
    fn service(&mut self, op: u64, b: &[u8], disk: Disk) -> Result<(), &'static str> {
        if op == SPAWN {
            let cmd = Command::decode(b).ok_or("Invalid launch request")?;
            return self.launch(&self.last_line.clone(), cmd, disk);
        }
        let arg = core::str::from_utf8(b).map_err(|_| "Invalid argument")?;
        match op {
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
                        &format!("[{}] {}", self.jobs[i].id(), self.jobs[i].line),
                    );
                }
            }
            KILL | FG => {
                let id = arg.parse::<u32>().ok().ok_or("Expected a job PID")?;
                let job = self
                    .jobs
                    .iter_mut()
                    .find(|j| j.pids.contains(&id))
                    .ok_or("No such shell job")?;
                if op == KILL {
                    job.stop();
                } else {
                    job.background = false;
                }
            }
            _ => return Err("Unsupported request"),
        }
        Ok(())
    }

    fn launch(&mut self, line: &str, mut cmd: Command, disk: Disk) -> Result<(), &'static str> {
        if self.jobs.len() >= 8 {
            return Err("Eight jobs already active");
        }
        let output = cmd.output.map(|p| resolve(&self.cwd, &p));
        if let Some(path) = &output {
            let leaf = path
                .strip_prefix("/tmp/")
                .ok_or("Output must be in /tmp (RAM)")?;
            if leaf.is_empty() || leaf.contains('/') || leaf.len() > 64 {
                return Err("Invalid temporary filename");
            }
            if self.jobs.iter().any(|j| j.output.as_ref() == Some(path)) {
                return Err("Output file busy");
            }
            if !self.tmp.contains_key(path)
                && self.tmp.len() + self.jobs.iter().filter(|j| j.output.is_some()).count() >= 16
            {
                return Err("Temporary directory full");
            }
        }
        let mut input = cmd.input.map(|p| resolve(&self.cwd, &p));
        let mut grant = None;
        let mut stages = Vec::new();
        for (n, argv) in cmd.stages.iter_mut().enumerate() {
            let path = if argv[0].contains('/') {
                resolve(&self.cwd, &argv[0])
            } else {
                format!("/bin/{}", argv[0])
            };
            let image = if let Some(name) = path.strip_prefix("/bin/") {
                let asset = PROGRAMS
                    .iter()
                    .find(|(program, _)| *program == name)
                    .ok_or("Command not found. Try ls /bin.")?
                    .1;
                if name == "cat" && argv.len() > 1 {
                    if n != 0 || input.is_some() || argv.len() != 2 {
                        return Err("Use cat FILE as the first stage");
                    }
                    let file = resolve(&self.cwd, &argv[1]);
                    if file.starts_with("/tmp/") {
                        input = Some(file);
                        argv.pop();
                    } else {
                        grant = Some(disk?.grant(&file)?);
                        argv[1] = file;
                    }
                }
                if asset == b"linux-text.elf" {
                    if argv.len() != 1 {
                        return Err("This filter reads stdin. Use < FILE or a pipe.");
                    }
                }
                crate::boot_asset(asset).ok_or("Program missing from boot image")?
            } else {
                disk?.grant(&path)?.bytes
            };
            argv[0] = path;
            stages.push(task::Stage {
                image,
                argv: argv.iter().map(String::as_str).collect(),
            });
        }
        let binding = tty::Binding {
            shell: false,
            size: self.size,
            input: input.is_none() && !cmd.background,
            output: output.is_none(),
        };
        let stdin = match input {
            Some(p) => self.read(&p, disk)?,
            None => Vec::new(),
        };
        let pids = task::sched::spawn_terminal(&stages, stdin, grant, binding)
            .ok_or("Launch failed. Expected a supported x86-64 ELF and available task slots.")?;
        if cmd.background {
            self.print(DIM, &format!("[{}] started", pids[0]));
            self.status = 0;
        }
        self.jobs.push(Job {
            partial: String::new(),
            results: (0..pids.len()).map(|_| None).collect(),
            pids,
            background: cmd.background,
            line: line.into(),
            output,
        });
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
            if next.len() <= 256 {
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
            if self.pending.len() < 256 {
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
                    self.print(PROMPT, &format!("{}{}", self.prompt, line));
                    self.prompt.clear();
                    self.last_line = line.clone();
                    if !line.trim().is_empty() && self.history.back() != Some(&line) {
                        if self.history.len() == 64 {
                            self.history.pop_front();
                        }
                        self.history.push_back(line.clone());
                    }
                } else if key == Enter || !line.is_empty() {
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
                self.edit.key(&mut self.input, key, 256);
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
    }
    pub fn shutdown(&mut self) {
        self.stop_jobs();
        if let Some(pid) = self.shell.take() {
            task::kill_user(pid);
            task::take_job(pid);
        }
        *self = Self::new();
    }

    fn row(fb: &mut Framebuffer, x: i32, y: i32, text: &str, color: u32) {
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
    pub fn draw(&mut self, fb: &mut Framebuffer, r: Rect, active: bool, compact: bool) {
        let face = fb.text_face();
        fb.set_text_face(if compact {
            TextFace::Terminal
        } else {
            TextFace::Bitmap
        });
        self.draw_contents(fb, r, active, compact);
        fb.set_text_face(face);
    }
    fn draw_contents(&mut self, fb: &mut Framebuffer, r: Rect, active: bool, compact: bool) {
        let bg = if compact { 0x13171c } else { 0 };
        fb.fill_rect(r.x, r.y, r.w, r.h, bg);
        let cols = ((r.w - 20) / 8).max(1) as usize;
        let rows = ((r.h - 16) / 18).max(2) as usize;
        self.size = [
            rows as u16,
            cols as u16,
            (cols * 8) as u16,
            (rows * 18) as u16,
        ];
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
                    Self::row(fb, x, y, part, *ink);
                    y += 18;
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
                },
            );
            if self.reader.is_none() {
                return;
            }
            let left = x + 8 * prefix.len() as i32;

            paint_field(
                fb,
                Rect::new(left - 6, y, r.x + r.w - left + 2, 16),
                &self.input,
                NORMAL,
                (0x435e72, 0xffffff),
                Some(&self.edit),
                active,
            );
        }
    }
}

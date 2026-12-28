//! Terminal job control. PTY input stays separate from shell history.
use super::super::{
    usb_browser::Browser,
    user::{
        command,
        scheduler::{Event, Scheduler},
    },
};
use super::*;
use alloc::collections::VecDeque;

#[derive(Default)]
pub(super) struct Jobs {
    pub(super) scheduler: Scheduler,
    foreground: Option<u32>,
    waiting: bool,
    finished: VecDeque<(u32, u64)>,
    partial: BTreeMap<u32, Vec<u8>>,
    editor: Editor,
}

fn error(status: u64) -> &'static str {
    match status {
        2 => "File not found.",
        5 => "Could not read or write the disk.",
        12 => "Not enough memory.",
        17 => "File already exists.",
        20 => "Not a folder.",
        21 => "That is a folder.",
        22 => "Invalid argument.",
        27 => "File exceeds 64 KiB.",
        28 => "Not enough disk space.",
        30 => "Select the root of KUI_DATA with use data first.",
        32 => "Pipe closed.",
        36 => "Path too long.",
        _ => "Program stopped unexpectedly.",
    }
}

impl Jobs {
    pub fn resize(&mut self, size: [u16; 4]) {
        self.scheduler.resize(size);
    }

    pub fn prompt(&self) -> Option<Prompt<'_>> {
        self.foreground?;
        Some(Prompt {
            prefix: "",
            shell: false,
            editor: Some(&self.editor),
        })
    }

    pub fn command(&mut self, cmd: &str, usb: &mut Browser, lines: &mut Transcript) -> bool {
        let (name, args) = cmd.split_once(char::is_whitespace).unwrap_or((cmd, ""));
        match name {
            "jobs" => {
                if self.scheduler.jobs().next().is_none() {
                    lines.line(DIM, "No running jobs.");
                }
                for job in self.scheduler.jobs() {
                    let state = if job.runnable() { "running" } else { "waiting" };
                    lines.line(NORMAL, &format!("{}  {state}  {}", job.id, job.name));
                }
            }
            "fg" | "wait" | "kill" => {
                let Ok(id) = args.trim().parse::<u32>() else {
                    lines.line(ERROR, "Enter a job number.");
                    return true;
                };
                if self.scheduler.jobs().any(|j| j.id == id) {
                    if name == "kill" {
                        self.scheduler.kill(id);
                        self.finish(id, 143, lines);
                    } else {
                        self.foreground = Some(id);
                        self.waiting = name == "wait";
                    }
                } else if let Some(index) = self
                    .finished
                    .iter()
                    .position(|&(job, _)| name == "wait" && job == id)
                {
                    let (_, status) = self.finished.remove(index).unwrap();
                    lines.line(NORMAL, &format!("[{id}] exit {status}"));
                } else {
                    lines.line(ERROR, "No such job.");
                }
            }
            _ if command::program(name.split(['|', '&']).next().unwrap_or("")) => {
                let result = command::parse(cmd).and_then(|pipeline| {
                    let background = pipeline.background;
                    let id = self
                        .scheduler
                        .spawn(pipeline, cmd.trim_end_matches('&').trim())?;
                    if background {
                        lines.line(DIM, &format!("[{id}]"));
                    } else {
                        self.foreground = Some(id);
                    }
                    Ok(())
                });
                if let Err(msg) = result {
                    lines.line(ERROR, msg);
                }
            }
            _ => return false,
        }
        self.poll(usb, lines);
        true
    }

    pub fn key(&mut self, key: KeyEvent, usb: &mut Browser, lines: &mut Transcript) -> bool {
        let Some(id) = self.foreground else {
            return false;
        };
        let end = match key {
            KeyEvent::Enter => b'\n',
            KeyEvent::Eof | KeyEvent::Control(4) => 4,
            KeyEvent::Interrupt | KeyEvent::Control(3) | KeyEvent::Escape => {
                self.scheduler.kill(id);
                self.finish(id, 130, lines);
                return true;
            }
            KeyEvent::PageUp
            | KeyEvent::PageDown
            | KeyEvent::Super
            | KeyEvent::F2
            | KeyEvent::F5 => return false,
            other => {
                self.editor.key(other, 200);
                return true;
            }
        };
        let mut input = self.editor.take().into_bytes();
        input.push(end);
        if !self.scheduler.send(id, &input) {
            self.scheduler.kill(id);
            self.finish(id, 130, lines);
            lines.line(ERROR, "Could not send input.");
        }
        self.poll(usb, lines);
        true
    }

    pub fn runnable(&self) -> bool {
        self.scheduler.jobs().any(|j| j.runnable())
    }

    fn finish(&mut self, id: u32, status: u64, lines: &mut Transcript) {
        if let Some(part) = self.partial.remove(&id).filter(|b| !b.is_empty()) {
            lines.line(NORMAL, &String::from_utf8_lossy(&part));
        }
        if self.foreground == Some(id) {
            self.foreground = None;
            self.editor.take();
            if self.waiting {
                lines.line(NORMAL, &format!("[{id}] exit {status}"));
            } else if !matches!(status, 0 | 130) {
                lines.line(ERROR, error(status));
            }
            self.waiting = false;
        } else {
            if self.finished.len() == 32 {
                self.finished.pop_front();
            }
            self.finished.push_back((id, status));
            lines.line(DIM, &format!("[{id}] exit {status}"));
        }
    }

    pub fn poll(&mut self, usb: &mut Browser, lines: &mut Transcript) {
        // Drain partial PTY writes without inserting newlines between chunks.
        for _ in 0..8 {
            let event = self.scheduler.tick(usb, |id, bytes| {
                let part = self.partial.entry(id).or_default();
                for &byte in bytes {
                    if byte == b'\n' {
                        if part.last() == Some(&b'\r') {
                            part.pop();
                        }
                        lines.line(NORMAL, &String::from_utf8_lossy(part));
                        part.clear();
                    } else {
                        if part.len() == terminal::LINE_LIMIT {
                            lines.line(NORMAL, &String::from_utf8_lossy(part));
                            part.clear();
                        }
                        part.push(byte);
                    }
                }
            });
            match event {
                Event::Idle | Event::Preempted => return,
                Event::Progress => (),
                Event::Finished(id, status) => self.finish(id, status, lines),
            }
        }
    }
}

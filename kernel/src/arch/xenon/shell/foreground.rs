//! Canonical input for the foreground PTY. The editor owns the draft until
//! Enter or EOF. Only the PTY echoes committed input into the transcript.
use super::super::user::{Process, State};
use super::*;

#[derive(Default)]
pub(super) struct Foreground {
    process: Option<Process>,
    editor: Editor,
    size: [u16; 4],
}

impl Foreground {
    pub fn launch(&mut self, lines: &mut Transcript) {
        let Ok(process) = Process::upper() else {
            lines.line(ERROR, "Could not start upper.");
            return;
        };
        process.master.resize(self.size);
        self.process = Some(process);
        self.poll(lines);
    }

    pub fn resize(&mut self, size: [u16; 4]) {
        self.size = size;
        if let Some(p) = &self.process {
            p.master.resize(size);
        }
    }

    pub fn prompt(&self) -> Option<Prompt<'_>> {
        self.process.as_ref()?;
        Some(Prompt {
            prefix: "",
            shell: false,
            editor: Some(&self.editor),
        })
    }

    pub fn key(&mut self, key: KeyEvent, lines: &mut Transcript) -> bool {
        let Some(p) = &self.process else {
            return false;
        };
        let end = match key {
            KeyEvent::Enter => b'\n',
            KeyEvent::Eof | KeyEvent::Control(4) => 4,
            KeyEvent::Interrupt | KeyEvent::Control(3) | KeyEvent::Escape => 3,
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
        if end == 3 {
            input.clear();
        }
        input.push(end);
        if p.master.write(&input) != Ok(input.len() as i64) {
            lines.line(ERROR, "Could not send input.");
            self.process = None;
        } else {
            self.poll(lines);
        }
        true
    }

    pub fn runnable(&self) -> bool {
        self.process.as_ref().is_some_and(Process::runnable)
    }

    pub fn poll(&mut self, lines: &mut Transcript) {
        let Some(p) = self.process.as_mut() else {
            return;
        };
        for _ in 0..8 {
            let state = p.step();
            let _ = p.master.read(4096, false, |bytes| {
                lines.print(NORMAL, &String::from_utf8_lossy(bytes));
                true
            });
            match state {
                State::Ready => continue,
                State::Preempted | State::Blocked => return,
                State::Exit(0 | 130) => (),
                State::Exit(_) | State::Fault(_) => {
                    lines.line(ERROR, "Program stopped unexpectedly.")
                }
            }
            self.editor.take();
            self.process = None;
            return;
        }
    }
}

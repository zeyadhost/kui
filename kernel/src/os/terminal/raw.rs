use super::*;
impl Terminal {
    pub(super) fn raw(&mut self, pid: u32, key: KeyEvent) -> bool {
        use KeyEvent::*;
        let c;
        let seq: &[u8] = match key {
            Char(ch) if ch.is_ascii() => {
                c = [ch as u8];
                &c
            }
            Control(byte) => {
                c = [byte];
                &c
            }
            SelectAll => b"\x01",
            Eof => b"\x04",
            Interrupt => b"\x03",
            Backspace => b"\x7f",
            Enter => b"\r",
            Escape => b"\x1b",
            Tab => b"\t",
            Up => b"\x1b[A",
            Down => b"\x1b[B",
            Right | SelectRight => b"\x1b[C",
            Left | SelectLeft => b"\x1b[D",
            Home | SelectHome => b"\x1b[H",
            End | SelectEnd => b"\x1b[F",
            Delete => b"\x1b[3~",
            PageUp => b"\x1b[5~",
            PageDown => b"\x1b[6~",
            _ => return false,
        };
        tty::raw_key(pid, seq)
    }
    pub(super) fn suspend_job(&mut self) {
        let Some(job) = self.jobs.iter_mut().find(|j| !j.background) else {
            return;
        };
        tty::suspend(&job.pids, true);
        job.background = true;
        let msg = format!("[{}] stopped  {}", job.id(), job.line);
        self.print(DIM, &msg);
        self.reader = None;
        self.pending.clear();
        self.editor.take();
        self.scroll = 0;
        self.status = 148;
        if let Some(shell) = self.shell {
            tty::reply(shell, self.status);
        }
    }
    pub(super) fn finish_screen(&mut self, pid: u32) {
        let Some(i) = self.screens.iter().position(|(p, _)| *p == pid) else {
            return;
        };
        let (_, s) = self.screens.swap_remove(i);
        self.lines.finish(&s);
    }
}

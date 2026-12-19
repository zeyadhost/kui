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
        self.input.clear();
        self.edit.reset(0);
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
        if s.alternate {
            return;
        }
        let mut rows = s.cells.chunks(s.width);
        if let Some(last) = rows
            .clone()
            .rposition(|row| row.iter().any(|c| c.byte != b' '))
        {
            for row in rows.by_ref().take(last + 1) {
                let line: String = row.iter().map(|c| c.byte as char).collect();
                let ink = row
                    .iter()
                    .find(|c| c.byte != b' ')
                    .map_or(NORMAL, |c| c.ink);
                self.print(
                    ink,
                    if line.trim_end().is_empty() {
                        "\n"
                    } else {
                        line.trim_end()
                    },
                );
            }
        }
    }
    pub(super) fn paint_screen(
        &mut self,
        fb: &mut Framebuffer,
        r: Rect,
        cols: usize,
        rows: usize,
        active: bool,
        bg: u32,
    ) -> bool {
        let Some(id) = self.foreground().map(Job::id) else {
            return false;
        };
        let Some((_, s)) = self.screens.iter_mut().find(|(pid, _)| *pid == id) else {
            return false;
        };
        s.resize(cols, rows);
        let cursor = if active && s.visible {
            Some(s.y * s.width + s.x.min(s.width - 1))
        } else {
            None
        };
        for (i, c) in s.cells.iter().enumerate() {
            let x = r.x + 10 + (i % s.width) as i32 * 8;
            let y = r.y + 8 + (i / s.width) as i32 * 18;
            let mut ink = c.ink;
            let mut paper = if c.paper == vt::DEFAULT_BG {
                bg
            } else {
                c.paper
            };
            if cursor == Some(i) {
                core::mem::swap(&mut ink, &mut paper);
            }
            if paper != bg {
                fb.fill_rect(x, y, 8, 18, paper);
            }
            if c.byte != b' ' {
                fb.draw_char(x, y, c.byte as char, ink, c.bold);
            }
        }
        true
    }
}

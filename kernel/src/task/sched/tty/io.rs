//! Linux tty ioctls and process groups. PTY traffic stays entirely in the
//! kernel, independent of whether the desktop Terminal window is open.
use super::*;
use vfs::{pty::Handle, EFAULT, EINVAL};
type Result64 = Result<i64, i64>;
fn get<const N: usize>(img: &UserImage, ptr: u64) -> Result<[u8; N], i64> {
    let mut b = [0; N];
    img.copy_from_user(ptr, &mut b).then_some(b).ok_or(EFAULT)
}
impl TaskSlot {
    pub(super) fn terminal_ioctl(&mut self, f: &TrapFrame, pty: Option<&Handle>) -> Result64 {
        let img = self.image.as_ref().ok_or(EFAULT)?;
        let put = |b: &[u8]| img.copy_to_user(f.rdx, b).map(|_| 0i64).ok_or(EFAULT);
        let settings = || {
            pty.map(Handle::settings)
                .unwrap_or_else(|| self.tty.as_ref().unwrap().settings)
        };
        // musl sign-extends ioctl commands with the read bit set (TIOCGPTN).
        // Linux interprets the low 32 bits as an unsigned int.
        let request = f.rsi as u32;
        match request {
            0x5401 => put(&settings().0),
            0x5402..=0x5404 => {
                let term = Termios(get(img, f.rdx)?);
                if let Some(p) = pty {
                    if request == 0x5404 {
                        p.flush(0)?;
                    }
                    p.configure(term);
                } else {
                    if request == 0x5404 {
                        self.stdin.clear();
                        self.stdin_offset = 0;
                    }
                    self.tty.as_mut().unwrap().settings = term;
                }
                Ok(0)
            }
            0x540b => {
                if let Some(p) = pty {
                    return p.flush(f.rdx);
                }
                if f.rdx > 2 {
                    return Err(EINVAL);
                }
                if f.rdx != 1 {
                    self.stdin.clear();
                    self.stdin_offset = 0;
                }
                if f.rdx != 0 {
                    self.tty.as_mut().unwrap().bytes.lock().clear();
                }
                Ok(0)
            }
            0x5413 => {
                let size = pty
                    .map(Handle::size)
                    .unwrap_or_else(|| self.tty.as_ref().unwrap().size);
                put(size.map(u16::to_le_bytes).as_flattened())
            }
            0x5414 => {
                let raw = get::<8>(img, f.rdx)?;
                let size =
                    core::array::from_fn(|i| u16::from_le_bytes([raw[i * 2], raw[i * 2 + 1]]));
                if let Some(p) = pty {
                    p.resize(size)
                } else {
                    self.tty.as_mut().unwrap().size = size
                }
                Ok(0)
            }
            0x541b => {
                let ready = pty
                    .map(Handle::available)
                    .unwrap_or_else(|| self.stdin.len() - self.stdin_offset);
                put(&(ready as i32).to_le_bytes())
            }
            0x540f => {
                let group = pty.map(Handle::pgid).unwrap_or_else(|| {
                    self.tty
                        .as_ref()
                        .unwrap()
                        .foreground
                        .load(Ordering::Relaxed)
                });
                put(&(if group == 0 { self.process.pgid } else { group }).to_le_bytes())
            }
            0x5410 => {
                let pgid = u32::from_le_bytes(get(img, f.rdx)?);
                if pgid == 0 || pgid > i32::MAX as u32 {
                    return Err(EINVAL);
                }
                if let Some(p) = pty {
                    if p.session() != Some(self.process.sid) {
                        return Err(-25);
                    }
                    p.set_pgid(pgid)
                } else {
                    self.tty
                        .as_mut()
                        .unwrap()
                        .foreground
                        .store(pgid, Ordering::Relaxed);
                }
                Ok(0)
            }
            // TIOCSCTTY starts the login session in the foreground.
            0x540e => {
                if let Some(p) = pty {
                    if self.process.sid != self.process.group {
                        return Err(-1);
                    }
                    p.claim(self.process.sid, self.process.pgid)?;
                }
                Ok(0)
            }
            0x80045430 | 0x40045431 | 0x80045439 | 0x5441 => {
                let p = pty.filter(|p| p.is_master()).ok_or(-25i64)?;
                match request {
                    0x80045430 => put(&p.number().to_le_bytes()),
                    0x40045431 => {
                        p.set_locked(i32::from_le_bytes(get(img, f.rdx)?) != 0);
                        Ok(0)
                    }
                    0x80045439 => put(&(p.locked() as i32).to_le_bytes()),
                    _ => self
                        .files
                        .as_mut()
                        .unwrap()
                        .attach_pty(p.open_slave(f.rdx)?, f.rdx),
                }
            }
            _ => Err(-25),
        }
    }
    fn timed_out(&mut self, term: Termios, n: usize) -> bool {
        if term.canonical() || term.timeout() == 0 || (term.min() > 0 && n == 0) {
            return false;
        }
        let now = pic_pit::uptime_ms();
        if self.process.tty_deadline == 0 || self.process.tty_pending != n {
            self.process.tty_deadline = now.saturating_add(term.timeout());
            self.process.tty_pending = n;
        }
        now >= self.process.tty_deadline
    }
    pub(super) fn pty_io(&mut self, p: &Handle, f: &TrapFrame) -> Result64 {
        match f.rax {
            0 => {
                let timeout = !p.is_master() && self.timed_out(p.settings(), p.available());
                p.read(f.rdx as usize, timeout, |b| {
                    self.image
                        .as_ref()
                        .unwrap()
                        .copy_to_user(f.rsi, b)
                        .is_some()
                })
            }
            1 => {
                let mut buf = [0; MAX_WRITE];
                let b = &mut buf[..MAX_WRITE.min(f.rdx as usize)];
                if !self.image.as_ref().unwrap().copy_from_user(f.rsi, b) {
                    return Err(EFAULT);
                }
                p.write(b)
            }
            16 => self.terminal_ioctl(f, Some(p)),
            _ => Err(-38),
        }
    }
    pub(super) fn desktop_read(&mut self, f: &TrapFrame) -> Option<i64> {
        let term = self.tty.as_ref()?.settings;
        let queued = self.stdin.len() - self.stdin_offset;
        let want = term.min().min(f.rdx as usize);
        if f.rdx != 0
            && if term.canonical() {
                queued == 0
            } else {
                (queued < want || (queued == 0 && term.timeout() != 0))
                    && !self.timed_out(term, queued)
            }
        {
            return None;
        }
        Some(self.read_fd(f.rdi, f.rsi, f.rdx).unwrap_or_else(|e| e))
    }
}
impl Scheduler {
    pub(super) fn process_group(&mut self, f: &TrapFrame) -> Result64 {
        let parent = &self.tasks[self.current].process;
        let caller = parent.group;
        let id = if f.rdi == 0 || matches!(f.rax, 111 | 112) {
            caller
        } else {
            u32::try_from(f.rdi).map_err(|_| -3i64)?
        };
        let target = &self
            .tasks
            .iter()
            .find(|t| t.pid == id && t.linux && t.state != TaskState::Exited)
            .ok_or(-3i64)?
            .process;
        if parent.job != target.job {
            return Err(-3);
        }
        match f.rax {
            111 | 121 => Ok(i64::from(target.pgid)),
            124 => Ok(i64::from(target.sid)),
            109 | 112 => {
                let sid = parent.sid;
                let group = target.group;
                if group != caller && target.parent != caller {
                    return Err(-3);
                }
                let new = if f.rax == 112 || f.rsi == 0 {
                    group
                } else {
                    u32::try_from(f.rsi).map_err(|_| EINVAL)?
                };
                if new > i32::MAX as u32 {
                    return Err(EINVAL);
                }
                if f.rax == 112 {
                    if self
                        .tasks
                        .iter()
                        .any(|t| t.process.pgid == group && t.state != TaskState::Exited)
                    {
                        return Err(-1);
                    }
                } else if target.sid != sid
                    || target.group == sid
                    || (new != group
                        && !self.tasks.iter().any(|t| {
                            t.process.sid == sid
                                && t.process.pgid == new
                                && t.state != TaskState::Exited
                        }))
                {
                    return Err(-1);
                }
                for t in &mut self.tasks {
                    if t.process.group == group {
                        t.process.pgid = new;
                        if f.rax == 112 {
                            t.process.sid = new
                        }
                    }
                }
                Ok(if f.rax == 112 { i64::from(new) } else { 0 })
            }
            _ => Err(-38),
        }
    }
    // Drain blocked PTY transfers and timeouts on scheduler ticks. Retry
    // immediately after a successful peer transfer to avoid a tick of latency.
    pub(crate) fn wake_ptys(&mut self) {
        for task in &mut self.tasks {
            if !matches!(task.state, TaskState::TtyRead | TaskState::TtyWrite) {
                continue;
            }
            let f = unsafe { &*(task.saved_rsp as *const TrapFrame) };
            if let Some(p) = task.files.as_ref().and_then(|files| files.pty(f.rdi)) {
                let result = task.pty_io(&p, f);
                if result != Err(-11) {
                    task.resume(result.unwrap_or_else(|e| e));
                }
            } else if task.state == TaskState::TtyRead && task.tty.is_some() {
                if let Some(n) = task.desktop_read(f) {
                    task.resume(n);
                }
            }
        }
    }
}

//! Canonical and raw terminal endpoints. The editor submits input to the foreground
//! reader. Blocked reads/writes resume through the task's saved syscall frame.
use super::*;
use vfs::pty::Termios;
mod io;
#[path = "../../../../userspace/sh/protocol.rs"]
pub mod protocol;
pub mod surface;

#[derive(Clone, Copy)]
pub struct Binding {
    pub shell: bool,
    pub size: [u16; 4],
    pub input: bool,
    pub output: bool,
}
pub struct Endpoint {
    pub binding: Binding,
    surface: Option<surface::Surface>,
    settings: Termios,
    foreground: u32,
    pub bytes: Vec<(bool, u8)>,
    pub size: [u16; 4],
}
impl Endpoint {
    pub fn new(binding: Binding) -> Self {
        Self {
            binding,
            surface: None,
            settings: Termios::default(),
            foreground: 0,
            bytes: Vec::with_capacity(4096),
            size: binding.size,
        }
    }
}
impl TaskSlot {
    fn waits_on_desktop(&self) -> bool {
        let f = unsafe { &*(self.saved_rsp as *const TrapFrame) };
        self.terminal_fd(f.rdi).is_some()
    }
    fn terminal_fd(&self, fd: u64) -> Option<u8> {
        let t = self.tty.as_ref()?;
        match self.files.as_ref()?.stdio(fd)? {
            0 if t.binding.input => Some(0),
            1 if t.binding.output => Some(1),
            2 => Some(2),
            _ => None,
        }
    }
    fn tty_write(&mut self, f: &TrapFrame) -> Option<u64> {
        let stderr = self.terminal_fd(f.rdi) == Some(2);
        let tty = self.tty.as_mut().unwrap();
        let n = (f.rdx as usize).min(MAX_WRITE);
        if tty.bytes.len() + n > tty.bytes.capacity() {
            return None;
        }
        let mut buf = [0; MAX_WRITE];
        if !self.image.as_ref()?.copy_from_user(f.rsi, &mut buf[..n]) {
            return Some(vfs::EFAULT as u64);
        }
        tty.bytes.extend(buf[..n].iter().map(|&b| (stderr, b)));
        Some(n as u64)
    }
    fn resume(&mut self, value: i64) {
        // Only called for a descheduled TTY waiter while holding SCHED.
        unsafe {
            (*(self.saved_rsp as *mut TrapFrame)).rax = value as u64;
        }
        self.process.tty_deadline = 0;
        self.state = TaskState::Ready;
    }
}
impl Scheduler {
    pub(super) fn tty_call(&mut self, f: &mut TrapFrame) -> Option<u64> {
        let rsp = f as *mut _ as u64;
        if matches!(f.rax, 109 | 111 | 112 | 121 | 124) {
            f.rax = abi(self.process_group(f));
            return Some(rsp);
        }
        let task = &mut self.tasks[self.current];
        if f.rax == 0x4b02 {
            f.rax = abi(task.surface_call(f));
            return Some(rsp);
        }
        task.process.tty_deadline = 0;
        if matches!(f.rax, 0 | 1 | 16) {
            if let Some(p) = task.files.as_ref().and_then(|files| files.pty(f.rdi)) {
                let result = task.pty_io(&p, f);
                if result == Err(-11) && !p.nonblock() {
                    return Some(self.switch(
                        rsp,
                        if f.rax == 0 {
                            TaskState::TtyRead
                        } else {
                            TaskState::TtyWrite
                        },
                    ));
                }
                f.rax = abi(result);
                if result.is_ok() {
                    self.wake_ptys();
                }
                return Some(rsp);
            }
        }
        let tty = task.tty.as_ref()?;
        if f.rax == protocol::REQUEST && tty.binding.shell {
            if f.rdx > protocol::MAX as u64 {
                return Some(set_error(f, rsp, vfs::EINVAL));
            }
            return Some(self.switch(rsp, TaskState::Request));
        }
        let stream = task.terminal_fd(f.rdi)?;
        match (f.rax, stream) {
            (0, 0) => match task.desktop_read(f) {
                Some(n) => f.rax = n as u64,
                None => return Some(self.switch(rsp, TaskState::TtyRead)),
            },
            (1, 1 | 2) => match task.tty_write(f) {
                None => return Some(self.switch(rsp, TaskState::TtyWrite)),
                Some(n) => f.rax = n,
            },
            (16, _) => f.rax = abi(task.terminal_ioctl(f, None)),
            _ => return None,
        }
        Some(rsp)
    }
}
fn with_task<R>(pid: u32, op: impl FnOnce(&mut TaskSlot) -> R) -> Option<R> {
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        let task = sched
            .tasks
            .iter_mut()
            .find(|t| t.pid == pid && t.tty.is_some())?;
        Some(op(task))
    })
}
pub fn drain(pid: u32, size: [u16; 4], out: &mut Vec<(bool, u8)>) -> bool {
    with_task(pid, |task| {
        let tty = task.tty.as_mut().unwrap();
        tty.size = size;
        out.append(&mut tty.bytes);
        if task.state == TaskState::TtyWrite && task.waits_on_desktop() {
            let frame = unsafe { &*(task.saved_rsp as *const TrapFrame) };
            if let Some(n) = task.tty_write(frame) {
                task.resume(n as i64)
            }
        }
        task.state == TaskState::TtyRead && task.waits_on_desktop() && !task.stopped
    })
    .unwrap_or(false)
}
pub fn submit(pid: u32, line: Option<&[u8]>) -> bool {
    with_task(pid, |task| {
        if task.state != TaskState::TtyRead || !task.waits_on_desktop() {
            return false;
        }
        let result = if let Some(bytes) = line {
            let f = unsafe { &*(task.saved_rsp as *const TrapFrame) };
            let (fd, ptr, count) = (f.rdi, f.rsi, f.rdx);
            task.stdin = bytes.to_vec();
            task.stdin_offset = 0;
            task.read_fd(fd, ptr, count).unwrap_or_else(|e| e)
        } else {
            -4
        };
        task.resume(result);
        true
    })
    .unwrap_or(false)
}
pub fn request(pid: u32) -> Option<(u64, Vec<u8>)> {
    with_task(pid, |task| {
        if task.state != TaskState::Request {
            return None;
        }
        let f = unsafe { &*(task.saved_rsp as *const TrapFrame) };
        let mut bytes = alloc::vec![0;f.rdx as usize];
        if !task.image.as_ref()?.copy_from_user(f.rsi, &mut bytes) {
            task.resume(vfs::EFAULT);
            return None;
        }
        task.state = TaskState::Reply;
        Some((f.rdi, bytes))
    })?
}
pub fn reply(pid: u32, status: u8) {
    with_task(pid, |task| {
        if task.state == TaskState::Reply {
            task.resume(status as i64)
        }
    });
}

pub fn settings(pid: u32) -> Option<Termios> {
    with_task(pid, |task| task.tty.as_ref().unwrap().settings)
}
/// Feed a complete raw key sequence even if the reader requested one byte.
/// The unread suffix remains queued for the next read.
pub fn raw_key(pid: u32, bytes: &[u8]) -> bool {
    with_task(pid, |task| {
        let term = task.tty.as_ref().unwrap().settings;
        if term.canonical() || task.stopped || task.state == TaskState::Exited {
            return false;
        }
        if task.stdin.len() - task.stdin_offset + bytes.len() > 4096 {
            return false;
        }
        task.stdin.drain(..task.stdin_offset);
        task.stdin_offset = 0;
        task.stdin
            .extend(bytes.iter().filter_map(|&b| term.input(b)));
        if term.echo() {
            let tty = task.tty.as_mut().unwrap();
            if tty.bytes.len() + bytes.len() <= tty.bytes.capacity() {
                tty.bytes.extend(bytes.iter().map(|&b| (false, b)));
            }
        }
        if task.state == TaskState::TtyRead && task.waits_on_desktop() {
            let f = unsafe { &*(task.saved_rsp as *const TrapFrame) };
            if let Some(n) = task.desktop_read(f) {
                task.resume(n);
            }
        }
        true
    })
    .unwrap_or(false)
}

/// Freezing is independent of wait state. A pipe or timer can become ready
/// while a process is suspended but it cannot run until continued.
pub fn suspend(pids: &[u32], stopped: bool) {
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        for i in 1..sched.tasks.len() {
            let task = &sched.tasks[i];
            let group = task.process.group;
            if task.linux && task.pid == group && pids.contains(&task.process.job) {
                sched.job_control(group, if stopped { 20 } else { 18 });
            }
        }
    })
}
pub fn stopped(pids: &[u32]) -> bool {
    gdt_idt::without_interrupts(|| {
        SCHED
            .lock()
            .tasks
            .iter()
            .any(|task| task.stopped && task.state != TaskState::Exited && pids.contains(&task.pid))
    })
}

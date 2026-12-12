//! Canonical terminal endpoints. The editor submits a line to the foreground
//! reader. Blocked reads/writes resume through the task's saved syscall frame.
use super::*;
#[path = "../../../../userspace/sh/protocol.rs"]
pub mod protocol;

#[derive(Clone, Copy)]
pub struct Binding {
    pub shell: bool,
    pub size: [u16; 4],
    pub input: bool,
    pub output: bool,
}
pub struct Endpoint {
    pub binding: Binding,
    pub bytes: Vec<(bool, u8)>,
    pub size: [u16; 4],
}
impl Endpoint {
    pub fn new(binding: Binding) -> Self {
        Self {
            binding,
            bytes: Vec::with_capacity(4096),
            size: binding.size,
        }
    }
}
impl TaskSlot {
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
        self.state = TaskState::Ready;
    }
}
impl Scheduler {
    pub(super) fn tty_call(&mut self, f: &mut TrapFrame) -> Option<u64> {
        let rsp = f as *mut _ as u64;
        let task = &mut self.tasks[self.current];
        let tty = task.tty.as_ref()?;
        if f.rax == protocol::REQUEST && tty.binding.shell {
            if f.rdx > protocol::MAX as u64 {
                return Some(set_error(f, rsp, vfs::EINVAL));
            }
            return Some(self.switch(rsp, TaskState::Request));
        }
        let stream = task.terminal_fd(f.rdi)?;
        match (f.rax, stream) {
            (0, 0) if f.rdx > 0 && task.stdin_offset == task.stdin.len() => {
                return Some(self.switch(rsp, TaskState::TtyRead))
            }
            (1, 1 | 2) => match task.tty_write(f) {
                None => return Some(self.switch(rsp, TaskState::TtyWrite)),
                Some(n) => f.rax = n,
            },
            (16, _) if f.rsi == 0x5413 => {
                let [rows, cols, x, y] = tty.size;
                let buf = [
                    rows.to_le_bytes(),
                    cols.to_le_bytes(),
                    x.to_le_bytes(),
                    y.to_le_bytes(),
                ];
                f.rax = if task
                    .image
                    .as_ref()?
                    .copy_to_user(f.rdx, buf.as_flattened())
                    .is_some()
                {
                    0
                } else {
                    vfs::EFAULT as u64
                }
            }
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
        if task.state == TaskState::TtyWrite {
            let frame = unsafe { &*(task.saved_rsp as *const TrapFrame) };
            if let Some(n) = task.tty_write(frame) {
                task.resume(n as i64)
            }
        }
        task.state == TaskState::TtyRead
    })
    .unwrap_or(false)
}
pub fn submit(pid: u32, line: Option<&[u8]>) -> bool {
    with_task(pid, |task| {
        if task.state != TaskState::TtyRead {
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

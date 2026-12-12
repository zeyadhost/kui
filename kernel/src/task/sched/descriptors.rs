//! Descriptor replacement and bidirectional local sockets. Only publish a
//! pair after both directions and the userspace result buffer are ready.
use super::*;

const NONBLOCK: u64 = 0x800;
const CLOEXEC: u64 = 0x80000;

impl Scheduler {
    pub(super) fn duplicate(
        &mut self,
        old: u64,
        new: Option<u64>,
        cloexec: bool,
    ) -> Result<i64, i64> {
        let files = self.tasks[self.current].files.as_mut().ok_or(vfs::EBADF)?;
        let replaced = new.map(|fd| files.endpoints(fd)).unwrap_or_default();
        let fd = files.duplicate(old, new, cloexec)?;
        if old != fd as u64 {
            // Acquire before releasing even if the two slots alias one pipe.
            for end in files.endpoints(old).into_iter().flatten() {
                self.pipes.retain(end);
            }
            for end in replaced.into_iter().flatten() {
                self.disconnect(end);
            }
        }
        Ok(fd as i64)
    }

    pub(super) fn socketpair(&mut self, f: &TrapFrame) -> Result<i64, i64> {
        if f.rdi != 1 {
            return Err(-97); // EAFNOSUPPORT: AF_UNIX only
        }
        if f.rdx != 0 {
            return Err(-93); // EPROTONOSUPPORT
        }
        let records = match f.rsi & !(NONBLOCK | CLOEXEC) {
            1 => false,    // SOCK_STREAM
            2 | 5 => true, // SOCK_DGRAM, SOCK_SEQPACKET
            _ => return Err(vfs::EINVAL),
        };
        self.create_pair(f.r10, f.rsi & (NONBLOCK | CLOEXEC), Some(records))
    }

    pub(super) fn create_pipe(&mut self, ptr: u64, flags: u64) -> Result<i64, i64> {
        self.create_pair(ptr, flags, None)
    }

    fn create_pair(&mut self, ptr: u64, flags: u64, socket: Option<bool>) -> Result<i64, i64> {
        if flags & !(NONBLOCK | CLOEXEC) != 0 {
            return Err(vfs::EINVAL);
        }
        let task = &mut self.tasks[self.current];
        let files = task.files.as_mut().ok_or(vfs::EBADF)?;
        let [a, b] = files.free_pair()?;
        let nonblock = flags & NONBLOCK != 0;
        let (r, w) = self.pipes.pair(nonblock)?;
        let reverse = if let Some(records) = socket {
            let (rx, tx) = match self.pipes.pair(nonblock) {
                Ok(pair) => pair,
                Err(error) => {
                    self.pipes.close(r);
                    self.pipes.close(w);
                    return Err(error);
                }
            };
            if records {
                self.pipes.records(r);
                self.pipes.records(rx);
            }
            Some((rx, tx))
        } else {
            None
        };
        let pair = [(a as i32).to_le_bytes(), (b as i32).to_le_bytes()];
        if task
            .image
            .as_ref()
            .and_then(|img| img.copy_to_user(ptr, pair.as_flattened()))
            .is_none()
        {
            self.pipes.close(r);
            self.pipes.close(w);
            if let Some((rx, tx)) = reverse {
                self.pipes.close(rx);
                self.pipes.close(tx);
            }
            return Err(vfs::EFAULT);
        }
        if let Some((rx, tx)) = reverse {
            files.socket(a, r, tx);
            files.socket(b, rx, w);
        } else {
            files.attach(a, r);
            files.attach(b, w);
        }
        for fd in [a, b] {
            files.set_cloexec(fd, flags & CLOEXEC != 0);
        }
        Ok(0)
    }
}

// SCHED serializes table mutations. Distribute new bindings to threads
// before returning to user mode. Open descriptions retain shared offsets.
impl Scheduler {
    pub(super) fn share_files(&mut self, index: usize, nr: u64) {
        let cwd = matches!(nr, 80 | 81 | 95);
        let id = |t: &TaskSlot| {
            if cwd {
                t.process.cwd_id
            } else {
                t.process.files_id
            }
        };
        let key = id(&self.tasks[index]);
        for other in 0..self.tasks.len() {
            if index == other
                || self.tasks[other].state == TaskState::Exited
                || id(&self.tasks[other]) != key
            {
                continue;
            }
            let Some(src) = self.tasks[index].files.as_ref() else {
                continue;
            };
            let mut new = src.clone();
            let Some(dst) = self.tasks[other].files.as_mut() else {
                continue;
            };
            if cwd {
                dst.cwd = new.cwd;
                dst.mask = new.mask;
                continue;
            }
            new.cwd = core::mem::take(&mut dst.cwd);
            new.mask = dst.mask;
            for end in new.ends() {
                self.pipes.retain(end);
            }
            let old = core::mem::replace(dst, new);
            for end in old.ends() {
                self.disconnect(end);
            }
        }
    }
}

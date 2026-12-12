//! Waiters keep their syscall frame on their own kernel stack. The scheduler
//! lock covers checking children, sleeping and publishing the exit record.
use super::*;

const ECHILD: i64 = -10;
const WNOHANG: u64 = 1;

fn status(child: &TaskSlot) -> i32 {
    if child.process.signal != 0 {
        return i32::from(child.process.signal);
    }
    if let Some(vector) = child.fault {
        return match vector {
            0 | 16 | 19 => 8, // SIGFPE
            1 | 3 => 5,       // SIGTRAP
            6 => 4,           // SIGILL
            17 => 7,          // SIGBUS
            _ => 11,          // SIGSEGV
        };
    }
    child.exit_code.map_or(9, |code| i32::from(code) << 8)
}

impl Scheduler {
    pub(super) fn wait_child(&mut self, index: usize, f: &TrapFrame) -> Option<Result<i64, i64>> {
        let requested = f.rdi as i32;
        if f.rdx & !WNOHANG != 0 || (requested != -1 && requested <= 0) {
            return Some(Err(vfs::EINVAL));
        }
        let parent = &self.tasks[index];
        let mut found = false;
        for (slot, child) in self.tasks.iter().enumerate() {
            if child.process.parent != parent.process.group
                || child.process.group != child.pid
                || (requested != -1 && child.pid != requested as u32)
            {
                continue;
            }
            found = true;
            if child.state != TaskState::Exited || self.group_alive(child.pid) {
                continue;
            }
            let image = parent.image.as_ref().unwrap();
            if f.r10 != 0 {
                // x86-64 struct rusage. User time is estimated from charged
                // timer ticks. Counters that kui doesn't collect remain zero.
                let mut usage = [0; 144];
                let hz = u64::from(pic_pit::timer_hz());
                usage[..8].copy_from_slice(&(child.ticks / hz).to_le_bytes());
                usage[8..16].copy_from_slice(&(child.ticks % hz * 1_000_000 / hz).to_le_bytes());
                if image.copy_to_user(f.r10, &usage).is_none() {
                    return Some(Err(vfs::EFAULT));
                }
            }
            if f.rsi != 0
                && image
                    .copy_to_user(f.rsi, &status(child).to_le_bytes())
                    .is_none()
            {
                return Some(Err(vfs::EFAULT));
            }
            // The slot becomes reusable only after all user copies succeed.
            let pid = child.pid;
            self.tasks[slot].process.parent = 0;
            return Some(Ok(i64::from(pid)));
        }
        if !found {
            Some(Err(ECHILD))
        } else if f.rdx & WNOHANG != 0 {
            Some(Ok(0))
        } else {
            None
        }
    }

    fn group_alive(&self, group: u32) -> bool {
        self.tasks
            .iter()
            .any(|t| t.process.group == group && t.state != TaskState::Exited)
    }

    pub(super) fn finish(&mut self, index: usize) {
        let task = &mut self.tasks[index];
        task.state = TaskState::Exited;
        task.process.queues.clear();
        task.stdin = Vec::new();
        task.stdin_offset = 0;
        let group = task.process.group;
        let tid = core::mem::take(&mut task.process.clear_tid);
        if tid != 0
            && task
                .image
                .as_ref()
                .and_then(|img| img.copy_to_user(tid, &[0; 4]))
                .is_some()
        {
            self.wake_futex(index, tid, 1);
        }
        self.release_files(index);
        if self.group_alive(group) {
            return;
        }
        // No init process in kui. Orphans are detached and reaped on exit.
        for t in &mut self.tasks {
            if t.process.parent == group {
                t.process.parent = 0;
            }
        }
        let Some(parent) = self
            .tasks
            .iter()
            .find(|t| t.pid == group)
            .map(|t| t.process.parent)
        else {
            return;
        };
        if parent == 0 {
            return;
        }
        for waiter in 0..self.tasks.len() {
            let task = &self.tasks[waiter];
            if task.process.group != parent || task.state != TaskState::Waiting {
                continue;
            }
            // Only a descheduled task can be Waiting. Its saved frame stays
            // live until it becomes runnable and resumes on its own stack.
            let frame = unsafe { &mut *(task.saved_rsp as *mut TrapFrame) };
            if let Some(result) = self.wait_child(waiter, frame) {
                frame.rax = abi(result);
                self.tasks[waiter].state = TaskState::Ready;
            }
        }
    }

    pub(super) fn exit_group(&mut self) {
        let current = &self.tasks[self.current];
        let group = current.process.group;
        let code = current.exit_code;
        let signal = current.process.signal;
        for i in 0..self.tasks.len() {
            let task = &mut self.tasks[i];
            if i != self.current && task.process.group == group && task.state != TaskState::Exited {
                task.exit_code = code;
                task.process.signal = signal;
                self.finish(i);
                drop(self.tasks[i].image.take());
            }
        }
    }
}

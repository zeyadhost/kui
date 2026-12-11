//! Pipe waits live in the saved syscall frame. No task spins or allocates in
//! a trap, and the scheduler lock covers both readiness tests and sleep.
use super::*;
use crate::vfs::pipe::{End, Pipes, EAGAIN};

impl Scheduler {
    pub(super) fn create_pipe(&mut self, ptr: u64, flags: u64) -> Result<i64, i64> {
        if flags & !(0x800 | 0x80000) != 0 {
            return Err(vfs::EINVAL);
        }
        let task = &mut self.tasks[self.current];
        let files = task.files.as_mut().ok_or(vfs::EBADF)?;
        let [a, b] = files.free_pair()?;
        let (r, w) = self.pipes.pair(flags & 0x800 != 0)?;
        let mut pair = [0; 8];
        pair[..4].copy_from_slice(&(a as i32).to_le_bytes());
        pair[4..].copy_from_slice(&(b as i32).to_le_bytes());
        if task
            .image
            .as_ref()
            .and_then(|img| img.copy_to_user(ptr, &pair))
            .is_none()
        {
            self.pipes.close(r);
            self.pipes.close(w);
            return Err(vfs::EFAULT);
        }
        files.attach(a, r);
        files.attach(b, w);
        Ok(0)
    }

    fn transfer(
        pipes: &mut Pipes,
        end: End,
        frame: &TrapFrame,
        image: &UserImage,
    ) -> Result<i64, i64> {
        match frame.rax {
            0 => pipes.read(end, frame.rdx as usize, |b| {
                image.copy_to_user(frame.rsi, b).is_some()
            }),
            1 => pipes.write(end, frame.rdx as usize, |b| {
                image.copy_from_user(frame.rsi, b)
            }),
            _ => Err(vfs::EBADF),
        }
    }

    pub(super) fn pipe_io(&mut self, frame: &mut TrapFrame, end: End) -> u64 {
        let rsp = frame as *mut TrapFrame as u64;
        let image = self.tasks[self.current].image.as_ref().unwrap();
        let result = Self::transfer(&mut self.pipes, end, frame, image);
        if result == Err(EAGAIN) && !end.nonblock {
            return self.switch(rsp, TaskState::Blocked(end));
        }
        frame.rax = abi(result);
        if matches!(result, Ok(n) if n > 0) {
            self.wake_peer(end);
        }
        rsp
    }

    fn wake_peer(&mut self, changed: End) {
        for task in &mut self.tasks {
            let TaskState::Blocked(end) = task.state else {
                continue;
            };
            if end.id != changed.id || end.writer == changed.writer {
                continue;
            }
            // The blocked task owns this saved frame on its private kernel
            // stack. Copy via its page tables, never the running task's CR3.
            let frame = unsafe { &mut *(task.saved_rsp as *mut TrapFrame) };
            let result = Self::transfer(&mut self.pipes, end, frame, task.image.as_ref().unwrap());
            if result != Err(EAGAIN) {
                frame.rax = abi(result);
                task.state = TaskState::Ready;
            }
            break;
        }
    }

    fn disconnect(&mut self, end: End) {
        self.pipes.close(end);
        self.wake_peer(end);
    }

    pub(super) fn close_fd(&mut self, fd: u64) -> Result<i64, i64> {
        let files = self.tasks[self.current].files.as_mut().ok_or(vfs::EBADF)?;
        let end = files.pipe_end(fd);
        files.close(fd)?;
        if let Some(end) = end {
            self.disconnect(end);
        }
        Ok(0)
    }

    pub(super) fn release_files(&mut self, index: usize) {
        if let Some(files) = self.tasks[index].files.take() {
            for end in files.ends() {
                self.disconnect(end);
            }
        }
    }
}

/// Wire producer stdout to consumer stdin before either process is runnable.
/// Only the producer receives the grant. The sink's output is private too.
pub fn run_pipeline(
    producer: (&[u8], &[&str]),
    consumer: (&[u8], &[&str]),
    file: Option<vfs::File>,
) -> Option<(u32, u32)> {
    if !LINUX_ABI.load(Ordering::Acquire) {
        return None;
    }
    let src = *producer.1.first()?;
    let dst = *consumer.1.first()?;
    if src == dst {
        return None;
    }
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        let (read, write) = sched.pipes.pair(false).ok()?;
        let mut start = |name: &str, (bytes, argv): (&[u8], &[&str]), end: End| {
            let pid = sched.spawn(name, Program::Linux { bytes, argv })?;
            let i = sched.tasks.iter().position(|t| t.pid == pid)?;
            let task = &mut sched.tasks[i];
            let mut files = Files::new(if end.writer { file } else { None });
            files.attach(usize::from(end.writer), end);
            task.files = Some(files);
            task.private_output = true;
            Some((i, pid))
        };
        let Some((index, reader)) = start(dst, consumer, read) else {
            sched.pipes.close(read);
            sched.pipes.close(write);
            return None;
        };
        let Some((_, writer)) = start(src, producer, write) else {
            sched.tasks[index].state = TaskState::Exited;
            sched.release_files(index);
            sched.pipes.close(write);
            drop(sched.tasks[index].image.take());
            return None;
        };
        Some((writer, reader))
    })
}

//! Pipe waits live in the saved syscall frame. No task spins or allocates in
//! a trap, and the scheduler lock covers both readiness tests and sleep.
use super::*;
use crate::vfs::pipe::{End, Pipes, EAGAIN};

impl Scheduler {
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


    fn iov(img: &UserImage, at: u64) -> Result<(u64, u64), i64> {
        let mut raw = [0; 16];
        if !img.copy_from_user(at, &mut raw) {
            return Err(vfs::EFAULT);
        }
        Ok((
            u64::from_le_bytes(raw[..8].try_into().unwrap()),
            u64::from_le_bytes(raw[8..].try_into().unwrap()),
        ))
    }

    fn vectored_len(img: &UserImage, frame: &TrapFrame) -> Result<u64, i64> {
        if frame.rdx > 1024 {
            return Err(vfs::EINVAL);
        }
        let mut total = 0u64;
        for i in 0..frame.rdx {
            let (_, len) = Self::iov(img, frame.rsi.checked_add(i * 16).ok_or(vfs::EFAULT)?)?;
            total = total.checked_add(len).ok_or(vfs::EINVAL)?;
            if total > 64 * 1024 * 1024 {
                return Err(vfs::EINVAL);
            }
        }
        Ok(total)
    }

    fn fill_from_iov(img: &UserImage, frame: &TrapFrame, mut dst: &mut [u8]) -> bool {
        let mut done = 0usize;
        for i in 0..frame.rdx {
            if done == dst.len() {
                return true;
            }
            let Ok((mut ptr, mut left)) = Self::iov(img, frame.rsi + i * 16) else {
                return false;
            };
            while left != 0 && done < dst.len() {
                let n = (left as usize).min(dst.len() - done);
                if !img.copy_from_user(ptr, &mut dst[done..done + n]) {
                    return false;
                }
                done += n;
                ptr += n as u64;
                left -= n as u64;
            }
        }
        done == dst.len()
    }

    fn drain_to_iov(img: &UserImage, frame: &TrapFrame, mut src: &[u8]) -> bool {
        let mut done = 0usize;
        for i in 0..frame.rdx {
            if done == src.len() {
                return true;
            }
            let Ok((mut ptr, mut left)) = Self::iov(img, frame.rsi + i * 16) else {
                return false;
            };
            while left != 0 && done < src.len() {
                let n = (left as usize).min(src.len() - done);
                if img.copy_to_user(ptr, &src[done..done + n]).is_none() {
                    return false;
                }
                done += n;
                ptr += n as u64;
                left -= n as u64;
            }
        }
        done == src.len()
    }

    fn transfer_vectored(
        pipes: &mut Pipes,
        end: End,
        frame: &TrapFrame,
        image: &UserImage,
    ) -> Result<i64, i64> {
        let total = Self::vectored_len(image, frame)? as usize;
        match frame.rax {
            19 => pipes.read(end, total, |b| Self::drain_to_iov(image, frame, b)),
            20 => pipes.write(end, total, |b| Self::fill_from_iov(image, frame, b)),
            _ => Err(vfs::EBADF),
        }
    }

    pub(super) fn vectored_pipe_io(&mut self, frame: &mut TrapFrame, end: End) -> u64 {
        let rsp = frame as *mut TrapFrame as u64;
        let image = self.tasks[self.current].image.as_ref().unwrap();
        let result = Self::transfer_vectored(&mut self.pipes, end, frame, image);
        if result == Err(EAGAIN) && !self.pipes.nonblock(end) {
            return self.switch(rsp, TaskState::Blocked(end));
        }
        frame.rax = abi(result);
        if result.is_ok() {
            self.wake_peer(end);
        }
        self.wake_polls();
        rsp
    }

    pub(super) fn pipe_io(&mut self, frame: &mut TrapFrame, end: End) -> u64 {
        let rsp = frame as *mut TrapFrame as u64;
        let image = self.tasks[self.current].image.as_ref().unwrap();
        let result = Self::transfer(&mut self.pipes, end, frame, image);
        if result == Err(EAGAIN) && !self.pipes.nonblock(end) {
            return self.switch(rsp, TaskState::Blocked(end));
        }
        frame.rax = abi(result);
        // An empty datagram still uses a record header and can unblock a peer.
        if result.is_ok() {
            self.wake_peer(end);
        }
        self.wake_polls();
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
            let image = task.image.as_ref().unwrap();
            let result = if matches!(frame.rax, 19 | 20) {
                Self::transfer_vectored(&mut self.pipes, end, frame, image)
            } else {
                Self::transfer(&mut self.pipes, end, frame, image)
            };
            if result != Err(EAGAIN) {
                frame.rax = abi(result);
                task.state = TaskState::Ready;
            }
        }
    }

    pub(super) fn disconnect(&mut self, end: End) {
        self.pipes.close(end);
        self.wake_peer(end);
        self.wake_polls();
    }

    pub(super) fn close_fd(&mut self, fd: u64) -> Result<i64, i64> {
        let files = self.tasks[self.current].files.as_mut().ok_or(vfs::EBADF)?;
        let local = files.local_handle(fd).is_some_and(|h| h.flags() & 3 != 0);
        let ends = files.endpoints(fd);
        files.close(fd)?;
        for end in ends.into_iter().flatten() {
            self.disconnect(end);
        }
        if local {
            crate::home::with(|fs| fs.sync())?;
        }
        Ok(0)
    }

    pub(super) fn release_files(&mut self, index: usize) {
        if let Some(files) = self.tasks[index].files.take() {
            if files.local || files.local_handle(1).is_some() {
                if crate::home::with(|fs| fs.sync()).is_err() {
                    crate::serial_println!("[home] failed to flush changes at exit");
                    if self.tasks[index].exit_code == Some(0) {
                        self.tasks[index].exit_code = Some(1)
                    }
                }
            }
            for end in files.ends() {
                self.disconnect(end);
            }
        }
    }
}

pub struct Stage<'a> {
    pub image: &'a [u8],
    pub argv: Vec<&'a str>,
}

// A shell result pins its exited slot until collected by PID. Byte buffers
// are reserved before dispatch so write(2) never takes the kernel heap lock.
#[derive(Default)]
pub struct JobOutput {
    pub out: Vec<u8>,
    pub err: Vec<u8>,
    pub tail: Vec<(bool, u8)>,
    pub overflow: bool,
    pub status: u8,
}

pub fn take_job(pid: u32) -> Option<JobOutput> {
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        let task = sched
            .tasks
            .iter_mut()
            .find(|t| t.pid == pid && t.state == TaskState::Exited)?;
        let mut output = task.capture.take()?;
        if let Some(tty) = task.tty.take() {
            output.tail = core::mem::take(&mut *tty.bytes.lock());
        }
        task.stdin = Vec::new();
        task.stdin_offset = 0;
        output.status = task
            .exit_code
            .unwrap_or_else(|| task.fault.map_or(130, |v| 128 + v));
        if output.overflow {
            output.status = 1;
        }
        Some(output)
    })
}

pub fn run_pipeline(
    producer: (&[u8], &[&str]),
    consumer: (&[u8], &[&str]),
    file: Option<vfs::File>,
) -> Option<(u32, u32)> {
    if producer.1.first()? == consumer.1.first()? {
        return None;
    }
    let stages = [
        Stage {
            image: producer.0,
            argv: producer.1.to_vec(),
        },
        Stage {
            image: consumer.0,
            argv: consumer.1.to_vec(),
        },
    ];
    let pids = launch(&stages, Vec::new(), file, false, None, None)?;
    Some((pids[0], pids[1]))
}

#[cfg(feature = "selftest")]
pub fn spawn_job(
    stages: &[Stage<'_>],
    input: Vec<u8>,
    file: Option<vfs::File>,
) -> Option<Vec<u32>> {
    launch(stages, input, file, true, None, None)
}

pub fn spawn_terminal(
    stages: &[Stage<'_>],
    input: Vec<u8>,
    file: Option<vfs::File>,
    binding: tty::Binding,
) -> Option<Vec<u32>> {
    launch(stages, input, file, true, Some(binding), None)
}

pub struct Session<'a> {
    pub cwd: &'a str,
    pub uid: u32,
    pub input: Option<crate::home::Handle>,
    pub output: Option<crate::home::Handle>,
}
#[cfg(feature = "selftest")]
pub fn launch_local(
    stages: &[Stage<'_>],
    input: Vec<u8>,
    file: Option<vfs::File>,
    binding: tty::Binding,
    session: Session<'_>,
) -> Option<Vec<u32>> {
    launch(stages, input, file, true, Some(binding), Some(session))
}
#[cfg(feature = "selftest")]
pub fn test_local(stages: &[Stage<'_>]) -> Option<Vec<u32>> {
    launch(
        stages,
        Vec::new(),
        None,
        true,
        None,
        Some(Session {
            cwd: "/home",
            uid: 1000,
            input: None,
            output: None,
        }),
    )
}
fn launch(
    stages: &[Stage<'_>],
    input: Vec<u8>,
    file: Option<vfs::File>,
    capture: bool,
    terminal: Option<tty::Binding>,
    session: Option<Session<'_>>,
) -> Option<Vec<u32>> {
    if !LINUX_ABI.load(Ordering::Acquire)
        || !(1..=16).contains(&stages.len())
        || input.len() > 65536
    {
        return None;
    }
    let mut pids = Vec::with_capacity(stages.len());
    let mut slots = Vec::with_capacity(stages.len());
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        // Install all images and descriptors while neither timers nor the
        // scheduler can observe a half-initialized pipeline.
        let started = (|| {
            for (n, stage) in stages.iter().enumerate() {
                let pid = sched.spawn(
                    stage.argv.first()?,
                    Program::Linux {
                        bytes: stage.image,
                        argv: &stage.argv,
                    },
                )?;
                let i = sched.tasks.iter().position(|t| t.pid == pid)?;
                slots.push(i);
                pids.push(pid);
                let task = &mut sched.tasks[i];
                task.files = Some(Files::new(if n == 0 { file } else { None }));
                task.private_output = true;
                if let Some(session) = &session {
                    let files = task.files.as_mut()?;
                    files.local = !stage.argv.first()?.starts_with("/data/");
                    files.cwd = String::from(session.cwd);
                    files.uid = session.uid;
                    // Only the bundled interactive browser can read an entire
                    // imported ISO. Never infer this privilege from argv alone.
                    files.browser = stage.argv.first() == Some(&"/bin/files")
                        && crate::boot_asset(b"files.elf")
                            .is_some_and(|b| core::ptr::eq(b, stage.image));
                    if n == 0 {
                        if let Some(h) = &session.input {
                            files.redirect(0, h.clone())
                        }
                    }
                    if n + 1 == stages.len() {
                        if let Some(h) = &session.output {
                            files.redirect(1, h.clone())
                        }
                    }
                }
                if capture {
                    let mut output = JobOutput::default();
                    if let Some(mut b) = terminal {
                        b.input &= n == 0;
                        b.output &= n + 1 == stages.len();
                        if b.shell {
                            task.files.as_mut()?.local = true;
                        }
                        task.tty = Some(tty::Endpoint::new(b));
                        task.process.pgid = pids[0];
                    }
                    if n + 1 == stages.len() && terminal.is_none() {
                        output.out.try_reserve_exact(65536).ok()?;
                    }
                    output.err.try_reserve_exact(2048).ok()?;
                    task.capture = Some(output);
                }
            }
            sched.tasks[slots[0]].stdin = input;
            for pair in slots.windows(2) {
                let (r, w) = sched.pipes.pair(false).ok()?;
                sched.tasks[pair[0]].files.as_mut()?.attach(1, w);
                sched.tasks[pair[1]].files.as_mut()?.attach(0, r);
            }
            Some(())
        })();
        if started.is_none() {
            for i in slots {
                sched.release_files(i);
                let task = &mut sched.tasks[i];
                task.state = TaskState::Exited;
                task.capture = None;
                task.tty = None;
                task.image = None;
                task.stdin = Vec::new();
            }
            return None;
        }
        Some(pids)
    })
}


/// Boot the display server without attaching it to a terminal or making its
/// output part of the shell job protocol. The server itself stays invisible
/// until the first X client connects.
pub fn xserver_job() -> Option<u32> {
    if !LINUX_ABI.load(Ordering::Acquire) {
        return None;
    }
    let alloc::borrow::Cow::Borrowed(bytes) =
        crate::home::with(|fs| fs.executable("/bin/xserver", 1000)).ok()?
    else {
        return None;
    };
    let mut files = Files::new(None);
    files.local = true;
    files.uid = 1000;
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        let pid = sched.spawn(
            "xserver",
            Program::Linux {
                bytes,
                argv: &["/bin/xserver"],
            },
        )?;
        let task = sched.tasks.iter_mut().find(|t| t.pid == pid)?;
        task.files = Some(files);
        task.tty = Some(tty::Endpoint::new(tty::Binding {
            shell: false,
            size: [0, 0, 0, 0],
            input: false,
            output: false,
        }));
        task.private_output = true;
        Some(pid)
    })
}

/// Launch GNU Emacs as a desktop client of the already running X server.
pub fn emacs_job() -> Option<u32> {
    if !LINUX_ABI.load(Ordering::Acquire) {
        return None;
    }
    let image = crate::home::with(|fs| fs.executable("/usr/local/bin/emacs", 1000)).ok()?;
    let mut files = Files::new(None);
    files.local = true;
    files.cwd = alloc::string::String::from("/home");
    files.uid = 1000;
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        let pid = sched.spawn_env(
            "emacs",
            Program::Linux {
                bytes: &image,
                argv: &["/usr/local/bin/emacs", "--no-splash"],
            },
            &[
                "PATH=/bin:/home/bin:/usr/local/bin",
                "HOME=/home",
                "TERM=xterm",
                "DISPLAY=:0",
                "SHELL=/bin/ash",
            ],
        )?;
        let task = sched.tasks.iter_mut().find(|t| t.pid == pid)?;
        task.files = Some(files);
        task.tty = Some(tty::Endpoint::new(tty::Binding {
            shell: false,
            size: [0, 0, 0, 0],
            input: false,
            output: false,
        }));
        task.private_output = true;
        Some(pid)
    })
}

/// Private desktop job. Grant the key only to the immutable bundled image,
/// never to a supplied path, argv, replacement file or user program.
pub fn monid_job(flag: &'static str, query: &[u8]) -> Option<u32> {
    if !matches!(flag, "--reddit" | "--weather" | "--help-search" | "--answers" | "--issues") {
        return None;
    }
    if !LINUX_ABI.load(Ordering::Acquire) || !(1..=96).contains(&query.len()) {
        return None;
    }
    let alloc::borrow::Cow::Borrowed(bytes) =
        crate::home::with(|fs| fs.executable("/bin/monid", 1000)).ok()?
    else {
        return None;
    };
    let mut capture = JobOutput::default();
    capture.out.try_reserve_exact(12 * 1024).ok()?;
    capture.err.try_reserve_exact(512).ok()?;
    let mut files = Files::new(None);
    files.local = true;
    files.uid = 1000;
    files.provider = Some(crate::home::Provider::Monid);
    let input = query.to_vec();
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        let pid = sched.spawn(
            "monid",
            Program::Linux {
                bytes,
                argv: &["/bin/monid", flag],
            },
        )?;
        let task = sched.tasks.iter_mut().find(|t| t.pid == pid)?;
        task.files = Some(files);
        task.private_output = true;
        task.stdin = input;
        task.capture = Some(capture);
        Some(pid)
    })
}

//! Linux process transitions are serialized under SCHED.
use super::*;
use alloc::{boxed::Box, sync::Arc};
type Handlers = Arc<Mutex<Vec<(u64, [u64; 4])>>>;
use vfs::{EFAULT, EINVAL};
const USER_END: u64 = 1 << 47;
type Result64 = Result<i64, i64>;

#[derive(Clone, Copy)]
pub(super) struct ProcessTimer {
    pub clock: u8,
    pub signal: u8,
    pub deadline: u64,
    pub interval: u64,
}

pub(super) struct Process {
    pub fp: Box<fpu::State>,

    pub parent: u32,
    pub job: u32,
    pub group: u32,
    pub pgid: u32,
    pub sid: u32,
    pub tty_deadline: u64,
    pub tty_pending: usize,
    pub job_event: u8,
    pub fs: u64,
    nice: i8,
    policy: u8,
    pub signal: u8,
    handlers: Handlers,
    interrupted: Vec<(TrapFrame, Box<fpu::State>, u64)>,
    pub clear_tid: u64,
    pub files_id: u32,
    pub cwd_id: u32,
    mask: u64,
    pending: u64,
    pub queues: Vec<messages::Handle>,
    pub timers: [Option<ProcessTimer>; 8],
    pub itimer_real: Option<ProcessTimer>,
}

fn timespec_ms(bytes: [u8; 16]) -> Result<u64, i64> {
    let sec = u64::from_le_bytes(bytes[..8].try_into().unwrap());
    let nsec = u64::from_le_bytes(bytes[8..].try_into().unwrap());
    if nsec >= 1_000_000_000 {
        return Err(EINVAL);
    }
    Ok(sec
        .saturating_mul(1000)
        .saturating_add((nsec + 999_999) / 1_000_000))
}

fn put_timespec(img: &UserImage, addr: u64, ms: u64) -> Result<(), i64> {
    put(
        img,
        addr,
        [(ms / 1000).to_le_bytes(), ((ms % 1000) * 1_000_000).to_le_bytes()]
            .as_flattened(),
    )
}

pub(super) fn timerfd_now(timer: &vfs::TimerFd) -> u64 {
    if timer.clock == 0 {
        super::realtime_ms()
    } else {
        pic_pit::uptime_ms()
    }
}

pub(super) fn timerfd_refresh(timer: &vfs::TimerFd) {
    let now = timerfd_now(timer);
    let mut state = timer.state.lock();
    if state.deadline == 0 || now < state.deadline {
        return;
    }
    let count = if state.interval == 0 {
        1
    } else {
        (now - state.deadline) / state.interval + 1
    };
    state.unread = state.unread.saturating_add(count);
    state.deadline = if state.interval == 0 {
        0
    } else {
        state.deadline.saturating_add(count.saturating_mul(state.interval))
    };
}

pub(super) fn timerfd_ready(timer: &vfs::TimerFd) -> bool {
    timerfd_refresh(timer);
    timer.state.lock().unread != 0
}

fn timer_clock_ms(clock: u8) -> u64 {
    if clock == 0 {
        super::realtime_ms()
    } else {
        pic_pit::uptime_ms()
    }
}

fn timer_remaining(timer: ProcessTimer) -> u64 {
    if timer.deadline == 0 {
        0
    } else {
        timer.deadline.saturating_sub(timer_clock_ms(timer.clock))
    }
}

fn timeval_ms(bytes: [u8; 16]) -> Result<u64, i64> {
    let sec = u64::from_le_bytes(bytes[..8].try_into().unwrap());
    let usec = u64::from_le_bytes(bytes[8..].try_into().unwrap());
    if usec >= 1_000_000 {
        return Err(EINVAL);
    }
    Ok(sec
        .saturating_mul(1000)
        .saturating_add((usec + 999) / 1000))
}

fn put_timeval(img: &UserImage, addr: u64, ms: u64) -> Result<(), i64> {
    put(
        img,
        addr,
        [(ms / 1000).to_le_bytes(), ((ms % 1000) * 1000).to_le_bytes()].as_flattened(),
    )
}

impl Process {
    pub fn new(pid: u32) -> Self {
        Self {
            fp: Box::new(fpu::State::reset()),

            parent: 0,
            job: pid,
            group: pid,
            pgid: pid,
            sid: pid,
            tty_deadline: 0,
            tty_pending: 0,
            job_event: 0,
            fs: 0,
            nice: 0,
            policy: 0,
            signal: 0,
            handlers: Arc::new(Mutex::new(Vec::new())),
            interrupted: Vec::new(),
            clear_tid: 0,
            files_id: pid,
            cwd_id: pid,
            mask: 0,
            pending: 0,
            queues: Vec::new(),
            timers: [None; 8],
            itimer_real: None,
        }
    }
    pub(super) fn has_pending(&self) -> bool {
        self.pending & !self.mask != 0
    }
    pub fn after_exec(&mut self) {
        *self.fp = fpu::State::reset();
        self.fp.restore();

        self.fs = 0;
        self.handlers.lock().retain(|(_, a)| a[0] == 1);
        self.interrupted.clear();
        self.clear_tid = 0;
    }

    fn getitimer_linux(&mut self, img: &UserImage, out: u64) -> Result64 {
        match self.itimer_real {
            Some(timer) => {
                put_timeval(img, out, timer.interval)?;
                put_timeval(img, out + 16, timer_remaining(timer))?;
            }
            None => {
                put_timeval(img, out, 0)?;
                put_timeval(img, out + 16, 0)?;
            }
        }
        Ok(0)
    }

    fn alarm_linux(&mut self, seconds: u64) -> i64 {
        let old = self
            .itimer_real
            .map_or(0, |timer| (timer_remaining(timer) + 999) / 1000);
        let value = seconds.saturating_mul(1000);
        self.itimer_real = (value != 0).then_some(ProcessTimer {
            clock: 1,
            signal: 14,
            deadline: pic_pit::uptime_ms().saturating_add(value),
            interval: 0,
        });
        old as i64
    }

    fn setitimer_linux(&mut self, img: &UserImage, new_addr: u64, old_addr: u64) -> Result64 {
        let spec = read::<32>(img, new_addr)?;
        let interval = timeval_ms(spec[..16].try_into().unwrap())?;
        let value = timeval_ms(spec[16..].try_into().unwrap())?;
        if old_addr != 0 {
            match self.itimer_real {
                Some(timer) => {
                    put_timeval(img, old_addr, timer.interval)?;
                    put_timeval(img, old_addr + 16, timer_remaining(timer))?;
                }
                None => {
                    put_timeval(img, old_addr, 0)?;
                    put_timeval(img, old_addr + 16, 0)?;
                }
            }
        }
        self.itimer_real = (value != 0).then_some(ProcessTimer {
            clock: 1,
            signal: 14,
            deadline: pic_pit::uptime_ms().saturating_add(value),
            interval,
        });
        Ok(0)
    }

    fn timer_create_linux(
        &mut self,
        img: &UserImage,
        clock: u8,
        event_addr: u64,
        out: u64,
    ) -> Result64 {
        let (signo, notify) = if event_addr == 0 {
            (14u64, 0u32)
        } else {
            (
                u32::from_le_bytes(read::<4>(img, event_addr + 8)?) as u64,
                u32::from_le_bytes(read::<4>(img, event_addr + 12)?),
            )
        };
        if notify != 0 || !(1..=64).contains(&signo) {
            return Err(EINVAL);
        }
        let Some(id) = self.timers.iter().position(Option::is_none) else {
            return Err(-11);
        };
        self.timers[id] = Some(ProcessTimer {
            clock,
            signal: signo as u8,
            deadline: 0,
            interval: 0,
        });
        put(img, out, &(id as u32).to_le_bytes())?;
        Ok(0)
    }

    fn timer_settime_linux(
        &mut self,
        img: &UserImage,
        id: usize,
        flags: u64,
        new_addr: u64,
        old_addr: u64,
    ) -> Result64 {
        let Some(mut timer) = self.timers[id] else {
            return Err(EINVAL);
        };
        let spec = read::<32>(img, new_addr)?;
        let interval = timespec_ms(spec[..16].try_into().unwrap())?;
        let value = timespec_ms(spec[16..].try_into().unwrap())?;
        if old_addr != 0 {
            put_timespec(img, old_addr, timer.interval)?;
            put_timespec(img, old_addr + 16, timer_remaining(timer))?;
        }
        timer.interval = interval;
        timer.deadline = if value == 0 {
            0
        } else if flags & 1 != 0 {
            value
        } else {
            timer_clock_ms(timer.clock).saturating_add(value)
        };
        self.timers[id] = Some(timer);
        Ok(0)
    }

    fn timer_gettime_linux(&mut self, img: &UserImage, id: usize, out: u64) -> Result64 {
        let Some(timer) = self.timers[id] else {
            return Err(EINVAL);
        };
        put_timespec(img, out, timer.interval)?;
        put_timespec(img, out + 16, timer_remaining(timer))?;
        Ok(0)
    }

    fn timer_delete_linux(&mut self, id: usize) -> Result64 {
        if self.timers[id].take().is_some() {
            Ok(0)
        } else {
            Err(EINVAL)
        }
    }

    fn timerfd_settime_linux(
        &mut self,
        img: &UserImage,
        timer: &vfs::TimerFd,
        flags: u64,
        new_addr: u64,
        old_addr: u64,
    ) -> Result64 {
        let spec = read::<32>(img, new_addr)?;
        let interval = timespec_ms(spec[..16].try_into().unwrap())?;
        let value = timespec_ms(spec[16..].try_into().unwrap())?;
        timerfd_refresh(timer);
        if old_addr != 0 {
            let state = timer.state.lock();
            let remaining = if state.deadline == 0 {
                0
            } else {
                state.deadline.saturating_sub(timerfd_now(timer))
            };
            put_timespec(img, old_addr, state.interval)?;
            put_timespec(img, old_addr + 16, remaining)?;
        }
        let deadline = if value == 0 {
            0
        } else if flags & 1 != 0 {
            value
        } else {
            timerfd_now(timer).saturating_add(value)
        };
        let mut state = timer.state.lock();
        state.interval = interval;
        state.deadline = deadline;
        Ok(0)
    }

    fn timerfd_gettime_linux(
        &mut self,
        img: &UserImage,
        timer: &vfs::TimerFd,
        out: u64,
    ) -> Result64 {
        timerfd_refresh(timer);
        let state = timer.state.lock();
        let remaining = if state.deadline == 0 {
            0
        } else {
            state.deadline.saturating_sub(timerfd_now(timer))
        };
        put_timespec(img, out, state.interval)?;
        put_timespec(img, out + 16, remaining)?;
        Ok(0)
    }
    pub fn quantum(&self) -> u8 {
        // Weighted round robin with bounded latency even at nice -20.
        match self.policy {
            5 => 1,
            3 => QUANTUM + 2,
            _ => match self.nice {
                -20..=-10 => 4,
                -9..=-1 => 3,
                0..=9 => QUANTUM,
                _ => 1,
            },
        }
    }
}
pub(super) fn set_fs(base: u64) {
    debug_assert!(base < USER_END);
    unsafe {
        core::arch::asm!("wrmsr",in("ecx")0xc0000100u32,in("eax")base as u32,in("edx")(base>>32) as u32,options(nostack))
    };
}
fn read<const N: usize>(img: &UserImage, addr: u64) -> Result<[u8; N], i64> {
    let mut buf = [0; N];
    img.copy_from_user(addr, &mut buf)
        .then_some(buf)
        .ok_or(EFAULT)
}
fn put(img: &UserImage, addr: u64, bytes: &[u8]) -> Result<(), i64> {
    img.copy_to_user(addr, bytes).ok_or(EFAULT)
}
fn rlimit(resource: u64) -> Option<[u64; 2]> {
    if resource > 15 {
        return None;
    }
    let current = match resource {
        3 => 8 * 1024 * 1024,
        6 => 256,
        7 => vfs::MAX_FDS as u64,
        _ => u64::MAX,
    };
    let maximum = match resource {
        6 => 256,
        7 => vfs::MAX_FDS as u64,
        _ => u64::MAX,
    };
    Some([current, maximum])
}

impl Scheduler {
    fn clone_task(&mut self, f: &TrapFrame) -> Result64 {
        let flags = if matches!(f.rax, 57 | 58) { 17 } else { f.rdi };
        let thread = flags & 0x10000 != 0;
        if thread {
            if flags & 0x10900 != 0x10900
                || flags & !(0x10900 | 0x600 | 0x40000 | 0x80000 | 0x100000 | 0x200000 | 0x400000)
                    != 0
                || f.rsi == 0
                || f.rsi >= USER_END
                || (flags & 0x80000 != 0 && f.r8 >= USER_END)
            {
                return Err(EINVAL);
            }
        } else if flags != 17 || (f.rax == 56 && f.rsi != 0) {
            return Err(EINVAL);
        }
        let p = &self.tasks[self.current];
        let shell = p.tty.as_ref().is_some_and(|t| t.binding.shell);
        if shell && thread {
            return Err(-1);
        }
        let src = p.image.as_ref().unwrap();
        if flags & 0x100000 != 0 {
            // Check and fault in CLONE_PARENT_SETTID before allocating a child.
            let old = read::<4>(src, f.rdx)?;
            put(src, f.rdx, &old)?;
        }
        let image = if thread {
            src.thread(f, f.rsi)
        } else {
            src.fork(f)
        }
        .ok_or(-12i64)?;
        let name = alloc::format!(
            "{}#{}",
            p.name.split('#').next().unwrap_or("child"),
            self.next_pid.ok_or(-11i64)?
        );
        let pid = self.install(&name, true, false, image).ok_or(-11i64)?;
        let p = &self.tasks[self.current];
        let mut proc = Process::new(pid);
        proc.fp.save();
        proc.mask = p.process.mask;
        if flags & 0x100000 != 0 {
            put(p.image.as_ref().unwrap(), f.rdx, &pid.to_le_bytes())?;
        }
        if flags & 0x400 != 0 {
            proc.files_id = p.process.files_id;
        }
        if flags & 0x200 != 0 {
            proc.cwd_id = p.process.cwd_id;
        }
        proc.parent = if thread { 0 } else { p.process.group };
        proc.fs = if thread && flags & 0x80000 != 0 {
            f.r8
        } else {
            p.process.fs
        };
        proc.policy = p.process.policy;
        proc.nice = p.process.nice;
        proc.job = if shell { pid } else { p.process.job };
        proc.pgid = p.process.pgid;
        proc.sid = p.process.sid;
        proc.handlers = if thread {
            p.process.handlers.clone()
        } else {
            Arc::new(Mutex::new(p.process.handlers.lock().clone()))
        };
        proc.queues = p.process.queues.clone();
        if thread {
            proc.group = p.process.group;
            if flags & 0x200000 != 0 {
                proc.clear_tid = f.r10;
            }
        } else {
            proc.interrupted = p.process.interrupted.clone();
        }
        let stdin = p.stdin[p.stdin_offset..].to_vec();
        let files = p.files.clone().unwrap();
        for end in files.ends() {
            self.pipes.retain(end)
        }
        let tty = p.tty.as_ref().map(tty::Endpoint::fork);
        if shell {
            self.tasks[self.current].files.as_mut().unwrap().grant = None;
            proc.pgid = pid;
        }
        let child = self.tasks.iter_mut().find(|t| t.pid == pid).unwrap();
        child.tty = tty;
        if shell {
            child.capture = Some(JobOutput::default());
        }
        child.files = Some(files);
        child.stdin = stdin;
        child.process = proc;
        child.private_output = true;
        Ok(pid as i64)
    }
    pub(super) fn wake_futex(&mut self, i: usize, addr: u64, count: u64) -> i64 {
        let cr3 = self.tasks[i].cr3;
        let mut n = 0;
        for t in &mut self.tasks {
            if n >= count {
                break;
            }
            if t.cr3 == cr3 && t.state == TaskState::Futex(addr) {
                unsafe { (*(t.saved_rsp as *mut TrapFrame)).rax = 0 };
                t.state = TaskState::Ready;
                n += 1;
            }
        }
        n as i64
    }
    fn sigaction(&mut self, f: &TrapFrame) -> Result64 {
        let sig = f.rdi;
        if !(1..=64).contains(&sig) || matches!(sig, 9 | 19) || f.r10 != 8 {
            return Err(EINVAL);
        }
        let t = &mut self.tasks[self.current];
        let img = t.image.as_ref().unwrap();
        let mut table = t.process.handlers.lock();
        let action = if f.rsi != 0 {
            let raw = read::<32>(img, f.rsi)?;
            let a: [u64; 4] = core::array::from_fn(|i| {
                u64::from_le_bytes(raw[i * 8..i * 8 + 8].try_into().unwrap())
            });
            // Simple handlers use the Linux SA_RESTORER calling convention.
            // SA_ONSTACK is safe to accept: without sigaltstack there is never
            // an alternate stack, so the bit cannot change delivery. CPython
            // sets it on every handler it installs. musl signal() sets
            // SA_RESTART. Blocking calls still return EINTR in kui. SIGCHLD
            // is sent only for exits (SA_NOCLDSTOP).
            if a[0] >= USER_END
                || a[1] & !0xdc000007 != 0
                || (a[0] > 1 && (a[2] == 0 || a[2] >= USER_END))
            {

                return Err(EINVAL);
            }

            Some(a)
        } else {
            None
        };
        if f.rdx != 0 {
            let old = table.iter().find(|x| x.0 == sig).map_or([0; 4], |x| x.1);
            put(img, f.rdx, old.map(u64::to_le_bytes).as_flattened())?;
        }
        if let Some(a) = action {
            table.retain(|x| x.0 != sig);
            if a[0] != 0 {
                table.push((sig, a));
            }
        }
        Ok(0)
    }
    fn signal(&mut self, f: &mut TrapFrame, target: u64, sig: u64) -> Result<u64, i64> {
        let rsp = f as *mut _ as u64;

        if sig > 64 {
            return Err(EINVAL);
        }
        let me = self.current;
        let sender = &self.tasks[me];
        // Group-directed job control is scoped to the caller's terminal job.
        // Preserve the underlying wait state (pipe, sleep, futex, etc).
        let requested = target as i32;
        if (requested == 0 || requested < -1) && matches!(sig, 0 | 18..=22) {
            let pgid = if requested == 0 {
                sender.process.pgid
            } else {
                requested.unsigned_abs()
            };
            let job = sender.process.job;
            let mut found = false;
            for slot in 1..self.tasks.len() {
                let target = &self.tasks[slot];
                if !target.linux
                    || target.state == TaskState::Exited
                    || target.process.pgid != pgid
                    || target.process.job != job
                    || target.process.group != target.pid
                {
                    continue;
                }
                found = true;
                if sig != 0
                    && (sig == 18 || !target.process.handlers.lock().iter().any(|x| x.0 == sig))
                {
                    self.job_control(target.pid, sig as u8);
                }
            }
            if !found {
                return Err(-3);
            }
            f.rax = 0;
            return Ok(if self.tasks[me].stopped {
                self.switch(rsp, TaskState::Ready)
            } else {
                rsp
            });
        }
        let i = self
            .tasks
            .iter()
            .position(|t| {
                t.linux
                    && t.state != TaskState::Exited
                    && t.pid as u64 == target
                    && (f.rax != 234 || t.process.group as u64 == f.rdi)
                    && (t.process.group == sender.process.group
                        || t.process.parent == sender.process.group)
            })
            .ok_or(-3i64)?;
        self.signal_one(f, i, sig, true)
    }
    // Deliver sig to one thread-group leader, index already validated. Used by
    // kill(2) after its permission check and by terminal-generated signals,
    // which are authority in themselves (the foreground process owns the tty).
    fn signal_one(&mut self, f: &mut TrapFrame, i: usize, sig: u64, answer: bool) -> Result<u64, i64> {
        let rsp = f as *mut _ as u64;
        let me = self.current;
        let t = &mut self.tasks[i];
        let action = t
            .process
            .handlers
            .lock()
            .iter()
            .find(|x| x.0 == sig)
            .map_or([0; 4], |x| x.1);
        // Only kill(2) answers a syscall with zero. Timer expiry, terminal
        // signals and pending delivery interrupt whichever frame is live;
        // zeroing its rax would corrupt the program mid-instruction stream.
        if answer {
            f.rax = 0;
        }
        if sig != 0 && t.process.mask & (1 << (sig - 1)) != 0 {
            if action[0] != 1 {
                t.process.pending |= 1 << (sig - 1);
            }
            return Ok(rsp);
        }
        if sig == 18 || ((19..=22).contains(&sig) && action[0] == 0) {
            let group = t.process.group;
            self.job_control(group, sig as u8);
            if self.tasks[me].stopped {
                return Ok(self.switch(rsp, TaskState::Ready));
            }
            if sig != 18 || action[0] <= 1 {
                return Ok(rsp);
            }
        }
        let t = &mut self.tasks[i];
        if sig == 0 || action[0] == 1 || (action[0] == 0 && matches!(sig, 17 | 18 | 23 | 28)) {
            return Ok(rsp);
        }
        if action[0] == 0 {
            if !matches!(sig,1..=16|24..=27|29..=31|34..=64) {
                return Err(EINVAL);
            }
            let group = t.process.group;
            for slot in 1..self.tasks.len() {
                if slot != me
                    && self.tasks[slot].process.group == group
                    && self.tasks[slot].state != TaskState::Exited
                {
                    self.tasks[slot].process.signal = sig as u8;
                    self.finish(slot);
                    self.tasks[slot].image = None;
                }
            }
            if self.tasks[me].process.group == group {
                self.tasks[me].process.signal = sig as u8;
                return Ok(self.exit(rsp));
            }
            return Ok(rsp);
        }
        Self::install_handler(t, (i == me).then_some(f), sig, action)?;
        Ok(rsp)
    }

    fn install_handler(
        t: &mut TaskSlot,
        live: Option<&mut TrapFrame>,
        sig: u64,
        action: [u64; 4],
    ) -> Result<(), i64> {
        if t.process.interrupted.len() >= 8 {
            return Err(-11);
        }
        let current = live.is_some();
        let dst = live.unwrap_or_else(|| {
            // Only descheduled tasks have a stable saved frame.
            unsafe { &mut *(t.saved_rsp as *mut TrapFrame) }
        });
        let sp = (dst.rsp.checked_sub(128 + 1024).ok_or(EFAULT)? & !15)
            .checked_sub(8)
            .ok_or(EFAULT)?;
        let image = t.image.as_ref().unwrap();
        put(image, sp, &action[2].to_le_bytes())?;
        if action[1] & 4 != 0 {
            let siginfo = sp + 16;
            put(image, siginfo, &[0; 128])?;
            put(image, siginfo, &(sig as u32).to_le_bytes())?;
            put(image, siginfo + 8, &(-4i32).to_le_bytes())?;
            put(image, sp + 160, &[0; 512])?;
        }
        if !current && t.state != TaskState::Ready {
            dst.rax = (-4i64) as u64;
            t.state = TaskState::Ready;
        }
        // Keep the original selectors, flags and register context kernel-owned.
        // The interrupted copy is taken before the handler arguments replace
        // rsi/rdx, or sigreturn would restore those instead of the program's
        // own registers.
        if current {
            t.process.fp.save();
        }
        t.process
            .interrupted
            .push((*dst, t.process.fp.clone(), t.process.mask));
        if action[1] & 4 != 0 {
            dst.rsi = sp + 16;
            dst.rdx = sp + 160;
        }
        t.process.mask |= action[3] & !((1 << 8) | (1 << 18));
        if action[1] & 0x40000000 == 0 {
            t.process.mask |= 1 << (sig - 1);
        }
        if action[1] & 0x80000000 != 0 {
            t.process.handlers.lock().retain(|x| x.0 != sig);
        }
        dst.rip = action[0];
        dst.rsp = sp;
        dst.rdi = sig;
        Ok(())
    }

    // A parent in select needs its handler to run even without a wait4.
    // When it killed the child itself, its live syscall frame is still in use.
    pub(super) fn child_exited(&mut self, parent: u32) {
        self.notify_handler(parent, 17);
    }

    // Notifications whose default disposition is to ignore the signal.
    pub(super) fn notify_handler(&mut self, pid: u32, signal: u64) {
        let Some((i, t)) = self
            .tasks
            .iter_mut()
            .enumerate()
            .find(|(_, t)| t.linux && t.pid == pid && t.state != TaskState::Exited)
        else {
            return;
        };
        let action = t
            .process
            .handlers
            .lock()
            .iter()
            .find(|x| x.0 == signal)
            .map_or([0; 4], |x| x.1);
        if action[0] <= 1 {
            return;
        }
        let bit = 1 << (signal - 1);
        if i == self.current
            || t.process.mask & bit != 0
            || Self::install_handler(t, None, signal, action).is_err()
        {
            t.process.pending |= bit;
        }
    }
    // Line discipline signal (VINTR/VQUIT/VSUSP). The recipient set is the
    // foreground process group recorded on the pty; delivery bypasses kill(2)
    // permission checks exactly like a real terminal driver. One signal per
    // thread group, targeting its leader.
    pub(super) fn terminal_signal(&mut self, f: &mut TrapFrame, sid: u32, pgid: u32, sig: u8) {
        let me = self.current;
        let mut slot = 1;
        while slot < self.tasks.len() {
            let target = self.tasks[slot].process.group == self.tasks[slot].pid
                && self.tasks[slot].linux
                && self.tasks[slot].state != TaskState::Exited
                && self.tasks[slot].process.sid == sid
                && self.tasks[slot].process.pgid == pgid;
            if target && slot != me {
                let _ = self.signal_one(f, slot, sig as u64, false);
            }
            slot += 1;
        }
    }
    pub(super) fn expire_timers(&mut self, f: &mut TrapFrame) -> Option<u64> {
        let mut deliveries: Vec<(usize, u8)> = Vec::new();
        for i in 1..self.tasks.len() {
            let process = &mut self.tasks[i].process;
            if let Some(timer) = &mut process.itimer_real {
                if timer.deadline != 0 && timer_clock_ms(timer.clock) >= timer.deadline {
                    deliveries.push((i, timer.signal));
                    timer.deadline = if timer.interval == 0 {
                        0
                    } else {
                        timer_clock_ms(timer.clock).saturating_add(timer.interval)
                    };
                }
            }
            for slot in &mut process.timers {
                if let Some(timer) = slot {
                    if timer.deadline != 0 && timer_clock_ms(timer.clock) >= timer.deadline {
                        deliveries.push((i, timer.signal));
                        timer.deadline = if timer.interval == 0 {
                            0
                        } else {
                            timer_clock_ms(timer.clock).saturating_add(timer.interval)
                        };
                    }
                }
            }
        }
        let mut switched = None;
        for (i, sig) in deliveries {
            if self.tasks[i].state == TaskState::Exited {
                continue;
            }
            if let Ok(next) = self.signal_one(f, i, u64::from(sig), false) {
                if i == self.current && next != f as *mut _ as u64 {
                    switched = Some(next);
                }
            }
        }
        switched
    }

    // A mask change or handler return can unblock another signal. Preserve
    // the interrupted syscall result even if delivery installs a new frame.
    pub(super) fn deliver_pending(&mut self, f: &mut TrapFrame) -> u64 {
        let rsp = f as *mut _ as u64;
        let i = self.current;
        loop {
            let t = &mut self.tasks[i];
            let pending = t.process.pending & !t.process.mask;
            let depth = t.process.interrupted.len();
            if pending == 0 || depth >= 8 {
                return rsp;
            }
            let bit = pending.trailing_zeros();
            t.process.pending &= !(1u64 << bit);
            let result = f.rax;
            match self.signal_one(f, i, bit as u64 + 1, false) {
                Err(e) => return set_error(f, rsp, e),
                Ok(next) if next != rsp => return next,
                _ => {}
            }
            if let Some(saved) = self.tasks[i].process.interrupted.get_mut(depth) {
                saved.0.rax = result;
                return rsp;
            }
            f.rax = result;
        }
    }

    pub(super) fn process_call(&mut self, f: &mut TrapFrame) -> Option<u64> {
        let rsp = f as *mut _ as u64;
        let i = self.current;
        let t = &mut self.tasks[i];
        let img = t.image.as_ref().unwrap();
        let p = &mut t.process;
        let result = match f.rax {
            13 => self.sigaction(f),
            14 if f.r10 != 8 => Err(EINVAL),
            14 => {
                let old = p.mask;
                let apply = || -> Result<u64, i64> {
                    let next = if f.rsi == 0 {
                        old
                    } else {
                        let bits = u64::from_le_bytes(read(img, f.rsi)?);
                        match f.rdi {
                            0 => old | bits,
                            1 => old & !bits,
                            2 => bits,
                            _ => return Err(EINVAL),
                        }
                    };
                    if f.rdx != 0 {
                        put(img, f.rdx, &old.to_le_bytes())?;
                    }
                    Ok(next & !((1 << 8) | (1 << 18)))
                };
                match apply() {
                    Err(e) => Err(e),
                    Ok(mask) => {
                        p.mask = mask;
                        f.rax = 0;
                        return Some(self.deliver_pending(f));
                    }
                }
            }
            15 => {
                if let Some((saved, fp, mask)) = p.interrupted.pop() {
                    fp.restore();
                    p.mask = mask;
                    *f = saved;
                    return Some(self.deliver_pending(f));
                } else {
                    Err(EINVAL)
                }
            }
            24 => {
                f.rax = 0;
                return Some(self.switch(rsp, TaskState::Ready));
            }
            53 => self.socketpair(f),
            56..=58 => self.clone_task(f),
            59 => match self.exec(f) {
                Ok(new) => return Some(new),
                Err(e) => Err(e),
            },
            61 => match self.wait_child(i, f) {
                Some(r) => r,
                None => return Some(self.switch(rsp, TaskState::Waiting)),
            },
            127 if f.rsi == 8 => put(img, f.rdi, &p.pending.to_le_bytes()).map(|_| 0),
            127 => Err(EINVAL),
            200 if (f.rdi as i32) <= 0 => Err(EINVAL),
            234 if (f.rdi as i32) <= 0 || (f.rsi as i32) <= 0 => Err(EINVAL),
            62 | 200 | 234 => match self.signal(
                f,
                if f.rax == 234 { f.rsi } else { f.rdi },
                if f.rax == 234 { f.rdx } else { f.rsi },
            ) {
                Ok(new) => return Some(new),
                Err(e) => Err(e),
            },
            110 => Ok(p.parent as i64),
            140 | 141 if f.rdi != 0 || (f.rsi != 0 && f.rsi != t.pid as u64) => Err(EINVAL),
            140 => Ok(20 - p.nice as i64),
            141 => {
                p.nice = (f.rdx as i32).clamp(-20, 19) as i8;
                Ok(0)
            }
            144 | 145 if f.rdi != 0 && f.rdi != t.pid as u64 => Err(-3),
            144 => match read::<4>(img, f.rdx) {
                Ok([0, 0, 0, 0]) if matches!(f.rsi, 0 | 3 | 5) => {
                    p.policy = f.rsi as u8;
                    Ok(0)
                }
                Ok(_) => Err(EINVAL),
                Err(e) => Err(e),
            },
            145 => Ok(p.policy as i64),
            158 => match f.rdi {
                0x1002 if f.rsi < USER_END => {
                    p.fs = f.rsi;
                    set_fs(p.fs);
                    Ok(0)
                }
                0x1003 => put(img, f.rsi, &p.fs.to_le_bytes()).map(|_| 0),
                _ => Err(EINVAL),
            },
            186 => Ok(t.pid as i64),
            202 if f.rdi % 4 != 0 => Err(EINVAL),
            202 => match f.rsi & !128 {
                0 if f.r10 == 0 => match read(img, f.rdi) {
                    Ok(word) if u32::from_le_bytes(word) == f.rdx as u32 => {
                        return Some(self.switch(rsp, TaskState::Futex(f.rdi)))
                    }
                    Ok(_) => Err(-11),
                    Err(e) => Err(e),
                },
                1 => Ok(self.wake_futex(i, f.rdi, f.rdx)),
                _ => Err(-38),
            },
            97 => match rlimit(f.rdi) {
                Some(values) => put(
                    img,
                    f.rsi,
                    [values[0].to_le_bytes(), values[1].to_le_bytes()].as_flattened(),
                )
                .map(|_| 0),
                None => Err(EINVAL),
            },
            302 if f.rdi != 0 && f.rdi != t.pid as u64 => Err(-3),
            302 => match rlimit(f.rsi) {
                None => Err(EINVAL),
                Some(values) => {
                    if f.rdx != 0 {
                        Err(-1)
                    } else if f.r10 != 0 {
                        put(
                            img,
                            f.r10,
                            [values[0].to_le_bytes(), values[1].to_le_bytes()].as_flattened(),
                        )
                        .map(|_| 0)
                    } else {
                        Ok(0)
                    }
                }
            },
            218 => {
                p.clear_tid = f.rdi;
                Ok(t.pid as i64)
            }
            36 if f.rdi != 0 => Err(EINVAL),
            36 => p.getitimer_linux(img, f.rsi),
            37 => Ok(p.alarm_linux(f.rdi)),
            38 if f.rdi != 0 => Err(EINVAL),
            38 => p.setitimer_linux(img, f.rsi, f.rdx),
            222 if !matches!(f.rdi, 0 | 1) => Err(EINVAL),
            222 => p.timer_create_linux(img, f.rdi as u8, f.rsi, f.rdx),
            223 if f.rdi >= 8 || f.rsi & !1 != 0 => Err(EINVAL),
            223 => p.timer_settime_linux(img, f.rdi as usize, f.rsi, f.rdx, f.r10),
            224 if f.rdi >= 8 => Err(EINVAL),
            224 => p.timer_gettime_linux(img, f.rdi as usize, f.rsi),
            226 if f.rdi >= 8 => Err(EINVAL),
            226 => p.timer_delete_linux(f.rdi as usize),
            283 if !matches!(f.rdi, 0 | 1) || f.rsi & !(0x800 | 0x80000) != 0 => Err(EINVAL),
            283 => match t.files.as_mut() {
                Some(files) => files.attach_timerfd(f.rdi as u8, f.rsi),
                None => Err(vfs::EBADF),
            },
            286 if f.rsi & !1 != 0 => Err(EINVAL),
            286 => match t.files.as_ref().and_then(|files| files.timerfd(f.rdi)) {
                Some(timer) => p.timerfd_settime_linux(img, &timer, f.rsi, f.rdx, f.r10),
                None => Err(vfs::EBADF),
            },
            287 => match t.files.as_ref().and_then(|files| files.timerfd(f.rdi)) {
                Some(timer) => p.timerfd_gettime_linux(img, &timer, f.rsi),
                None => Err(vfs::EBADF),
            },
            97 | 302 => (|| {
                let resource = if f.rax == 97 { f.rdi } else { f.rsi };
                if f.rax == 302 && !(f.rdi == 0 || f.rdi == t.pid as u64) {
                    return Err(-3);
                }
                if !matches!(resource, 3 | 7) {
                    return Err(EINVAL);
                }
                let (cur, max) = if resource == 3 {
                    (8 * 1024 * 1024u64, u64::MAX)
                } else {
                    (1024, 512 * 1024)
                };
                let (old_addr, new_addr) = if f.rax == 97 {
                    (f.rsi, 0)
                } else {
                    (f.r10, f.rdx)
                };
                if new_addr != 0 {
                    let raw = read::<16>(img, new_addr)?;
                    if u64::from_le_bytes(raw[..8].try_into().unwrap()) > u64::from_le_bytes(raw[8..].try_into().unwrap()) {
                        return Err(EINVAL);
                    }
                }
                if old_addr != 0 {
                    put(img, old_addr, [cur.to_le_bytes(), max.to_le_bytes()].as_flattened())?;
                }
                Ok(0)
            })(),
            131 => (|| {
                if f.rdx != 0 {
                    put(img, f.rdx, &[0; 24])?;
                }
                if f.rsi == 0 {
                    return Ok(0);
                }
                let raw = read::<24>(img, f.rsi)?;
                let flags = u32::from_le_bytes(raw[8..12].try_into().unwrap());
                let size = u64::from_le_bytes(raw[16..24].try_into().unwrap());
                if flags & !3 != 0 || flags & 2 == 0 && size < 2048 {
                    Err(EINVAL)
                } else {
                    Ok(0)
                }
            })(),
            229 if matches!(f.rdi, 0 | 1 | 4 | 5 | 7) => {
                let resolution = if matches!(f.rdi, 0 | 5) {
                    [1u64, 0]
                } else {
                    [0, pic_pit::resolution_ns()]
                };
                put(
                    img,
                    f.rsi,
                    [resolution[0].to_le_bytes(), resolution[1].to_le_bytes()].as_flattened(),
                )
                .map(|_| 0)
            }

            228 if matches!(f.rdi, 1 | 4 | 7) => {
                let ms = pic_pit::uptime_ms();
                put(
                    img,
                    f.rsi,
                    [
                        (ms / 1000).to_le_bytes(),
                        ((ms % 1000) * 1000000).to_le_bytes(),
                    ]
                    .as_flattened(),
                )
                .map(|_| 0)
            }
            _ => return None,
        };
        f.rax = abi(result);
        Some(rsp)
    }
}

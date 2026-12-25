use alloc::{collections::VecDeque, string::String, vec::Vec};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use spin::Mutex;

use super::user::{Program, UserImage};
use super::{
    ProcSnapshot, SYS_BEEP, SYS_EXIT, SYS_GETPID, SYS_MONOTONIC_MS, SYS_STOPWATCH_COMMAND,
    SYS_STOPWATCH_REPORT, SYS_TICKS, SYS_WRITE, SYS_YIELD,
};
use crate::arch::{
    gdt_idt::{self, TrapFrame},
    pic_pit,
};
use crate::mm::{allocator, paging, pmm};
use crate::vfs::{
    self,
    pipe::{End, Pipes},
    Files,
};
pub mod compositor;
pub mod gateway;
mod descriptors;
mod filesystem;
#[cfg(feature = "selftest")]
pub use ipc::test_local;
#[cfg(feature = "selftest")]
pub use ipc::{launch_local, Session};
mod inet;
mod ipc;
pub use inet::poll_inet;
mod parallel;
mod poll;
mod process;
#[cfg(feature = "selftest")]
pub use parallel::{check_ap_fault, linux_worker_count, probe_batch, worker_count};
mod exec;
mod fpu;
pub(crate) fn init_worker_fp() {
    fpu::configure(false)
}
mod messages;
mod wait;
use process::Process;
pub mod tty;
#[cfg(feature = "selftest")]
pub use ipc::spawn_job;
pub use ipc::{emacs_job, monid_job, run_pipeline, spawn_terminal, take_job, xserver_job, JobOutput, Stage};

// Bound interrupt-time round-robin scans. Grow storage only in spawn context.
const MAX_TASKS: usize = 256;
const QUANTUM: u8 = 2;
const MAX_WRITE: usize = 128;
const LINUX_CAPTURE_BYTES: usize = 1024;
pub const LINUX_INPUT_BYTES: usize = 180;
const STOPWATCH_QUEUE: usize = 8;

static REALTIME_BASE_SEC: AtomicU64 = AtomicU64::new(0);
static REALTIME_BASE_UPTIME: AtomicU64 = AtomicU64::new(0);

pub(super) fn realtime_ms() -> u64 {
    let now = pic_pit::uptime_ms();
    if REALTIME_BASE_SEC.load(Ordering::Relaxed) == 0 {
        if let Some(sec) = crate::drivers::rtc::unix_seconds() {
            REALTIME_BASE_UPTIME.store(now, Ordering::Relaxed);
            REALTIME_BASE_SEC.store(sec, Ordering::Relaxed);
        }
    }
    let sec = REALTIME_BASE_SEC.load(Ordering::Relaxed);
    let up = REALTIME_BASE_UPTIME.load(Ordering::Relaxed);
    sec.saturating_mul(1000).saturating_add(now.saturating_sub(up))
}

struct Stopwatch {
    pending: VecDeque<u8>,
    elapsed_ms: u64,
    running: bool,
}

#[derive(Clone, Copy)]
pub struct StopwatchFault {
    pub pid: u32,
    pub vector: u8,
    pub elapsed_ms: u64,
    running: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TaskState {
    Ready,
    Running,
    Display,
    Gpu,
    Blocked(End),
    Poll(u64),
    TtyRead,
    TtyWrite,
    Request,
    Reply,
    Waiting,
    Futex(u64),
    Message(u64),
    Inet(u64),
    Sleeping(u64),
    Exited,
}

impl TaskState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Running => "running",
            Self::Display => "display",
            Self::Gpu => "gpu",
            Self::TtyRead | Self::TtyWrite | Self::Request | Self::Reply => "tty",
            Self::Inet(_)
            | Self::Message(_)
            | Self::Futex(_)
            | Self::Waiting
            | Self::Blocked(_)
            | Self::Poll(_) => "blocked",
            Self::Sleeping(_) => "sleeping",
            Self::Exited => "exited",
        }
    }
}

struct TaskSlot {
    process: Process,
    pid: u32,
    name: String,
    ring: u8,
    state: TaskState,
    stopped: bool,
    saved_rsp: u64,
    kernel_stack_top: u64,
    cr3: u64,
    ticks: u64,
    syscalls: u64,
    last_msg: String,
    image: Option<UserImage>,
    stopwatch: Option<Stopwatch>,
    linux: bool,
    parallel_native: bool,
    needs_bsp: bool,
    files: Option<Files>,
    private_output: bool,
    tty: Option<tty::Endpoint>,
    capture: Option<JobOutput>,
    stdin: Vec<u8>,
    stdin_offset: usize,
    exit_code: Option<u8>,
    fault: Option<u8>,
    fault_detail: Option<(u64, u64, u64, u64)>,
}

impl TaskSlot {
    fn read_fd(&mut self, fd: u64, ptr: u64, count: u64) -> Result<i64, i64> {
        let mut input = &self.stdin[self.stdin_offset..];
        let image = self.image.as_ref().ok_or(vfs::EFAULT)?;
        if let Some(timer) = self.files.as_ref().and_then(|files| files.timerfd(fd)) {
            if count < 8 {
                return Err(vfs::EINVAL);
            }
            process::timerfd_refresh(&timer);
            let mut state = timer.state.lock();
            if state.unread == 0 {
                return Err(-11);
            }
            let expirations = core::mem::take(&mut state.unread);
            drop(state);
            return image
                .copy_to_user(ptr, &expirations.to_le_bytes())
                .map(|_| 8)
                .ok_or(vfs::EFAULT);
        }
        let n = self
            .files
            .as_mut()
            .ok_or(vfs::EBADF)?
            .read(fd, count, &mut input, |data| {
                image.copy_to_user(ptr, data).is_some()
            })?;
        self.stdin_offset = self.stdin.len() - input.len();
        Ok(n)
    }

    fn write(&mut self, ptr: u64, len: u64, stderr: bool) -> u64 {
        if len > MAX_WRITE as u64 {
            return (-22i64) as u64; // EINVAL
        }
        let mut buf = [0; MAX_WRITE];
        let bytes = &mut buf[..len as usize];
        if !self
            .image
            .as_ref()
            .is_some_and(|img| img.copy_from_user(ptr, bytes))
        {
            return (-14i64) as u64; // EFAULT; preserve the previous message
        }

        if let Some(capture) = &mut self.capture {
            let stream = if stderr {
                &mut capture.err
            } else {
                &mut capture.out
            };
            if len as usize > stream.capacity() - stream.len() {
                capture.overflow = true;
                return (-27i64) as u64; // EFBIG
            }
            stream.extend_from_slice(bytes);
            return len;
        }

        // Spawn reserves enough space for even one replacement character per
        // input byte, so writes never need to grow the buffer.
        if !self.linux {
            self.last_msg.clear();
        }
        for chunk in bytes.utf8_chunks() {
            let needed = chunk.valid().len() + usize::from(!chunk.invalid().is_empty()) * 3;
            if self.linux && self.last_msg.len() + needed > LINUX_CAPTURE_BYTES {
                break;
            }
            self.last_msg.push_str(chunk.valid());
            if !chunk.invalid().is_empty() {
                self.last_msg.push(char::REPLACEMENT_CHARACTER);
            }
        }
        len
    }
}

struct Scheduler {
    pipes: Pipes,
    tasks: Vec<TaskSlot>,
    current: usize,
    elapsed: u8,
    ap_cursor: usize,
    next_pid: Option<u32>,
    pending_reap: Option<usize>,
    old_image: Option<UserImage>,
    stopwatch_fault: Option<StopwatchFault>,
}

static SCHED: Mutex<Scheduler> = Mutex::new(Scheduler {
    pipes: Pipes::new(),
    tasks: Vec::new(),
    current: 0,
    elapsed: 0,
    ap_cursor: 0,
    next_pid: Some(1),
    pending_reap: None,
    old_image: None,
    stopwatch_fault: None,
});
static SCHED_ACTIVE: AtomicBool = AtomicBool::new(false);
static SWITCHES: AtomicU64 = AtomicU64::new(0);
static SYSCALLS: AtomicU64 = AtomicU64::new(0);
static LINUX_ABI: AtomicBool = AtomicBool::new(false);

impl Scheduler {
    fn spawn(&mut self, name: &str, program: Program<'_>) -> Option<u32> {
        self.spawn_env(name, program, &[])
    }

    fn spawn_env(&mut self, name: &str, program: Program<'_>, env: &[&str]) -> Option<u32> {
        self.reap();
        let linux = matches!(program, Program::Linux { .. });
        let stopwatch = matches!(program, Program::Stopwatch);
        let bounded = matches!(program, Program::Counter | Program::Heartbeat);
        let image = UserImage::new_with_env(program, env, None)?;
        let pid = self.install(name, linux, stopwatch, image)?;
        self.tasks
            .iter_mut()
            .find(|t| t.pid == pid)?
            .parallel_native = bounded;
        Some(pid)
    }

    fn install(&mut self, name: &str, linux: bool, clock: bool, image: UserImage) -> Option<u32> {
        let index = self
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                t.state == TaskState::Exited && t.capture.is_none() && t.process.parent == 0
            })
            // Keep the last output for each executable until we need the slot.
            .filter(|(_, t)| !t.linux || (linux && t.name == name) || self.tasks.len() >= MAX_TASKS)
            .min_by_key(|(_, t)| (!(linux && t.linux && t.name == name), t.linux, t.pid))
            .map(|(i, _)| i)
            .unwrap_or(self.tasks.len());
        if index >= MAX_TASKS {
            return None;
        }
        if index == self.tasks.len() {
            self.tasks.try_reserve(1).ok()?;
        }
        let pid = self.next_pid?;
        let mut task_name = String::new();
        task_name.try_reserve_exact(name.len()).ok()?;
        task_name.push_str(name);
        let mut msg = String::new();
        msg.try_reserve_exact(if linux {
            LINUX_CAPTURE_BYTES
        } else {
            3 * MAX_WRITE
        })
        .ok()?;
        let stopwatch = clock.then(|| Stopwatch {
            pending: VecDeque::with_capacity(STOPWATCH_QUEUE),
            elapsed_ms: 0,
            running: false,
        });
        let task = TaskSlot {
            process: Process::new(pid),
            pid,
            name: task_name,
            ring: 3,
            stopped: false,
            state: TaskState::Ready,
            saved_rsp: image.initial_frame(),
            kernel_stack_top: image.kernel_stack_top(),
            cr3: image.cr3(),
            ticks: 0,
            syscalls: 0,
            last_msg: msg,
            image: Some(image),
            stopwatch,
            linux,
            parallel_native: false,
            needs_bsp: false,
            files: None,
            private_output: false,
            tty: None,
            capture: None,
            stdin: Vec::new(),
            stdin_offset: 0,
            exit_code: None,
            fault: None,
            fault_detail: None,
        };
        if index == self.tasks.len() {
            self.tasks.push(task);
        } else {
            self.tasks[index] = task;
        }
        self.next_pid = pid.checked_add(1);
        Some(pid)
    }

    // The exit trap's Rust dispatcher still runs on the outgoing kernel stack
    // until the assembly epilogue installs its return value as RSP.
    fn reap(&mut self) {
        drop(self.old_image.take());
        if let Some(index) = self.pending_reap.take() {
            drop(self.tasks[index].image.take());
        }
    }

    fn switch(&mut self, frame_rsp: u64, outgoing: TaskState) -> u64 {
        let current = self.current;
        self.tasks[current].saved_rsp = frame_rsp;
        self.tasks[current].state = outgoing;
        self.elapsed = 0;
        let n = self.tasks.len();
        // PID 0 is always runnable. If it is alone, the search wraps to itself.
        let next = (1..=n)
            .map(|step| (current + step) % n)
            .find(|&index| {
                self.tasks[index].state == TaskState::Ready && !self.tasks[index].stopped
            })
            .expect("no runnable compositor");
        self.resume(next)
    }

    fn resume(&mut self, next: usize) -> u64 {
        self.elapsed = 0;
        let current = self.current;
        if next != current {
            self.tasks[current].process.fp.save();
        }
        gpu_trace!("switch", self.tasks[next].pid);
        self.current = next;
        let task = &mut self.tasks[next];
        task.state = TaskState::Running;
        task.needs_bsp = false;
        if next != current {
            SWITCHES.fetch_add(1, Ordering::Relaxed);
            gdt_idt::set_tss_rsp0(task.kernel_stack_top);
            task.process.fp.restore();
            process::set_fs(task.process.fs);
            unsafe { paging::switch_cr3(task.cr3) };
        }
        task.saved_rsp
    }

    fn exit(&mut self, frame_rsp: u64) -> u64 {
        self.finish(self.current);
        self.pending_reap = Some(self.current);
        self.switch(frame_rsp, TaskState::Exited)
    }
}

pub fn init() {
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        if SCHED_ACTIVE.load(Ordering::Acquire) {
            return;
        }
        fpu::init();
        sched.tasks.reserve_exact(4);
        let kernel_stack_top = gdt_idt::initial_rsp0();
        sched.tasks.push(TaskSlot {
            process: Process::new(0),
            pid: 0,
            name: String::from("kui-compositor"),
            ring: 0,
            stopped: false,
            state: TaskState::Running,
            saved_rsp: 0,
            kernel_stack_top,
            cr3: paging::kernel_cr3(),
            ticks: 0,
            syscalls: 0,
            last_msg: String::new(),
            image: None,
            stopwatch: None,
            linux: false,
            parallel_native: false,
            needs_bsp: false,
            files: None,
            private_output: false,
            tty: None,
            capture: None,
            stdin: Vec::new(),
            stdin_offset: 0,
            exit_code: None,
            fault: None,
            fault_detail: None,
        });
        gdt_idt::set_tss_rsp0(kernel_stack_top);
        LINUX_ABI.store(gdt_idt::init_syscall(), Ordering::Release);
        for (name, program) in [
            ("counter", Program::Counter),
            ("heartbeat", Program::Heartbeat),
        ] {
            if sched.spawn(name, program).is_none() {
                crate::serial_println!("[kui] could not start Ring-3 process {}", name);
            }
        }
        SCHED_ACTIVE.store(true, Ordering::Release);
    });
}


pub fn current_user_bytes(addr: u64, bytes: &mut [u8]) -> bool {
    let sched = SCHED.lock();
    sched.tasks[sched.current]
        .image
        .as_ref()
        .is_some_and(|image| image.copy_from_user(addr, bytes))
}

pub fn spawn_user_worker(name: &str) -> Option<u32> {
    if !SCHED_ACTIVE.load(Ordering::Acquire) {
        return None;
    }
    gdt_idt::without_interrupts(|| SCHED.lock().spawn(name, Program::Heartbeat))
}

pub fn run_linux(bytes: &[u8], argv: &[&str], input: &[u8]) -> Option<u32> {
    run_linux_with_file(bytes, argv, input, None)
}

pub fn run_linux_with_file(
    bytes: &[u8],
    argv: &[&str],
    input: &[u8],
    file: Option<vfs::File>,
) -> Option<u32> {
    if !LINUX_ABI.load(Ordering::Acquire) || input.len() > LINUX_INPUT_BYTES {
        return None;
    }
    let name = *argv.first()?;
    let mut stdin = Vec::new();
    stdin.try_reserve_exact(input.len()).ok()?;
    stdin.extend_from_slice(input);
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        let pid = sched.spawn(name, Program::Linux { bytes, argv })?;
        let task = sched.tasks.iter_mut().find(|task| task.pid == pid)?;
        task.stdin = stdin;
        task.files = Some(Files::new(file));
        task.private_output = file.is_some();
        Some(pid)
    })
}

pub struct LinuxSnapshot {
    pub pid: u32,
    pub state: &'static str,
    pub exit: Option<u8>,
    pub fault: Option<u8>,
    pub output: String,
}

pub fn linux_snapshot(name: &str) -> Option<LinuxSnapshot> {
    gdt_idt::without_interrupts(|| {
        let sched = SCHED.lock();
        let task = sched
            .tasks
            .iter()
            .filter(|task| task.linux && task.name == name)
            .max_by_key(|task| task.pid)?;
        Some(LinuxSnapshot {
            pid: task.pid,
            state: task.state.as_str(),
            exit: task.exit_code,
            fault: task.fault,
            output: task.last_msg.clone(),
        })
    })
}

pub fn stopwatch_command(command: u8) -> Option<(u32, bool)> {
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        let index = sched
            .tasks
            .iter()
            .position(|task| task.state != TaskState::Exited && task.stopwatch.is_some());
        let (task, started) = if let Some(index) = index {
            (&mut sched.tasks[index], false)
        } else {
            let pid = sched.spawn("stopwatch", Program::Stopwatch)?;
            (sched.tasks.iter_mut().find(|task| task.pid == pid)?, true)
        };
        let stopwatch = task.stopwatch.as_mut()?;
        if stopwatch.pending.len() == STOPWATCH_QUEUE {
            return None;
        }
        stopwatch.pending.push_back(command);
        Some((task.pid, started))
    })
}

pub fn stopwatch_snapshot() -> Option<(u32, u64, bool)> {
    gdt_idt::without_interrupts(|| {
        SCHED.lock().tasks.iter().find_map(|task| {
            (task.state != TaskState::Exited).then_some(())?;
            let stopwatch = task.stopwatch.as_ref()?;
            Some((task.pid, stopwatch.elapsed_ms, stopwatch.running))
        })
    })
}

pub fn test_stopwatch_fault() -> Option<u32> {
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        let task = sched.tasks.iter_mut().find(|task| {
            task.state != TaskState::Exited
                && task.stopwatch.as_ref().is_some_and(|clock| clock.running)
        })?;
        let clock = task.stopwatch.as_mut()?;
        if clock.pending.len() == STOPWATCH_QUEUE
            || clock.pending.contains(&super::STOPWATCH_TEST_FAULT)
        {
            return None;
        }
        clock.pending.push_back(super::STOPWATCH_TEST_FAULT);
        Some(task.pid)
    })
}

pub fn take_stopwatch_fault() -> Option<StopwatchFault> {
    gdt_idt::without_interrupts(|| SCHED.lock().stopwatch_fault.take())
}

pub fn resume_stopwatch(checkpoint: StopwatchFault) -> Option<u32> {
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        if sched
            .tasks
            .iter()
            .any(|task| task.state != TaskState::Exited && task.stopwatch.is_some())
        {
            return None;
        }
        let pid = sched.spawn("stopwatch", Program::Stopwatch)?;
        let task = sched.tasks.iter_mut().find(|task| task.pid == pid)?;
        let clock = task.stopwatch.as_mut()?;
        clock.elapsed_ms = checkpoint.elapsed_ms;
        clock.running = checkpoint.running;
        // This task has never run. Seed the registers its entry point uses.
        let frame = unsafe { &mut *(task.saved_rsp as *mut TrapFrame) };
        frame.r12 = checkpoint.elapsed_ms;
        frame.r13 = pic_pit::uptime_ms();
        frame.r14 = u64::from(checkpoint.running);
        Some(pid)
    })
}

pub fn stop_stopwatch() -> Option<u32> {
    let (pid, _, _) = stopwatch_snapshot()?;
    kill_user(pid).then_some(pid)
}

pub fn kill_user(pid: u32) -> bool {
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        let Some(index) = sched.tasks.iter().position(|t| {
            t.pid == pid
                && t.ring == 3
                && matches!(
                    t.state,
                    TaskState::Ready
                        | TaskState::Display
                        | TaskState::Inet(_)
                        | TaskState::Message(_)
                        | TaskState::Futex(_)
                        | TaskState::Waiting
                        | TaskState::Blocked(_)
                        | TaskState::Sleeping(_)
                        | TaskState::TtyRead
                        | TaskState::TtyWrite
                        | TaskState::Gpu
                        | TaskState::Request
                        | TaskState::Reply
                )
        }) else {
            return false;
        };
        // A desktop job can have a supervisor and several descendants.
        // Interrupt the whole launch, including children blocked on I/O.
        for i in 1..sched.tasks.len() {
            let t = &sched.tasks[i];
            if (i == index || t.process.job == pid)
                && !matches!(t.state, TaskState::Exited | TaskState::Running)
            {
                sched.tasks[i].process.signal = 2;
                sched.finish(i);
                sched.tasks[i].image = None;
            }
        }
        true
    })
}

pub fn snapshot() -> Vec<ProcSnapshot> {
    gdt_idt::without_interrupts(|| {
        SCHED
            .lock()
            .tasks
            .iter()
            .map(|t| ProcSnapshot {
                pid: t.pid,
                name: t.name.clone(),
                ring: t.ring,
                state: if t.stopped {
                    "stopped"
                } else {
                    t.state.as_str()
                },
                ticks: t.ticks,
                syscalls: t.syscalls,
                last_msg: if t.private_output {
                    String::new()
                } else {
                    t.last_msg.clone()
                },
            })
            .collect()
    })
}

pub fn context_switches() -> u64 {
    SWITCHES.load(Ordering::Relaxed)
}

pub fn total_syscalls() -> u64 {
    SYSCALLS.load(Ordering::Relaxed)
}

// The following entry points run with IF cleared by the BSP's interrupt gates.
pub(crate) fn current_pid() -> u32 {
    let sched = SCHED.lock();
    sched.tasks[sched.current].pid
}

pub(crate) fn on_timer_tick(frame_rsp: u64) -> u64 {
    if !SCHED_ACTIVE.load(Ordering::Acquire) {
        return frame_rsp;
    }
    let mut sched = SCHED.lock();
    sched.reap();
    let current = sched.current;
    let now = pic_pit::uptime_ms();
    sched.wake_ptys();
    for task in &mut sched.tasks {
        if matches!(task.state, TaskState::Sleeping(until) if now >= until) {
            task.state = TaskState::Ready;
        }
    }
    sched.wake_polls();
    if let Some(next) = sched.expire_timers(unsafe { &mut *(frame_rsp as *mut TrapFrame) }) {
        return next;
    }
    sched.dispatch_native();
    sched.tasks[current].ticks += 1;
    sched.elapsed += 1;
    if sched.elapsed >= sched.tasks[current].process.quantum() {
        sched.switch(frame_rsp, TaskState::Ready)
    } else {
        frame_rsp
    }
}

pub(crate) fn kill_current_and_switch(frame_rsp: u64, vector: u8) -> u64 {
    let mut sched = SCHED.lock();
    sched.reap();
    let current = sched.current;
    let frame = unsafe { &*(frame_rsp as *const TrapFrame) };
    let cr2: u64;
    unsafe { core::arch::asm!("mov {}, cr2", out(reg) cr2, options(nomem, nostack)) };
    sched.tasks[current].fault = Some(vector);
    sched.tasks[current].fault_detail = Some((frame.rip, frame.err_code, frame.rsp, cr2));
    let task = &sched.tasks[sched.current];
    if let Some(clock) = &task.stopwatch {
        sched.stopwatch_fault = Some(StopwatchFault {
            pid: task.pid,
            vector,
            elapsed_ms: clock.elapsed_ms,
            running: clock.running,
        });
    }
    sched.exit(frame_rsp)
}

pub(crate) fn on_syscall(frame_rsp: u64) -> u64 {
    let frame = unsafe { &mut *(frame_rsp as *mut TrapFrame) };
    if frame.cs & 3 == 0 && frame.rax == 0x4b03 && SCHED_ACTIVE.load(Ordering::Acquire) {
        return compositor::enter(frame_rsp);
    }
    if frame.cs & 3 != 3 || !SCHED_ACTIVE.load(Ordering::Acquire) {
        frame.rax = (-1i64) as u64; // EPERM
        return frame_rsp;
    }
    let mut sched = SCHED.lock();
    sched.reap();
    let current = sched.current;
    let task = &mut sched.tasks[current];
    if task.linux {
        frame.rax = (-38i64) as u64;
        return frame_rsp;
    }
    task.syscalls += 1;
    SYSCALLS.fetch_add(1, Ordering::Relaxed);
    frame.rax = match frame.rax {
        SYS_WRITE => task.write(frame.rdi, frame.rsi, false),
        SYS_YIELD => {
            frame.rax = 0;
            return sched.switch(frame_rsp, TaskState::Ready);
        }
        SYS_GETPID => u64::from(task.pid),
        SYS_TICKS => pic_pit::ticks(),
        SYS_MONOTONIC_MS => pic_pit::uptime_ms(),
        SYS_STOPWATCH_COMMAND => task
            .stopwatch
            .as_mut()
            .and_then(|stopwatch| stopwatch.pending.pop_front())
            .map_or(0, u64::from),
        SYS_STOPWATCH_REPORT => {
            if let Some(stopwatch) = &mut task.stopwatch {
                stopwatch.elapsed_ms = frame.rdi;
                stopwatch.running = frame.rsi != 0;
            }
            0
        }
        SYS_BEEP => {
            crate::drivers::pcspeaker::play_tone(frame.rdi as u32, frame.rsi as u32);
            0
        }
        SYS_EXIT => return sched.exit(frame_rsp),
        _ => (-38i64) as u64, // ENOSYS
    };
    frame_rsp
}

pub(crate) fn on_linux_syscall(frame_rsp: u64) -> u64 {
    let mut sched = SCHED.lock();
    sched.reap();
    let current = sched.current;
    let nr = unsafe { (*(frame_rsp as *const TrapFrame)).rax };
    let rsp = linux_dispatch(&mut sched, frame_rsp);
    if matches!(
        nr,
        2 | 3 | 22 | 32 | 33 | 41 | 43 | 53 | 72 | 80 | 81 | 85 | 95 | 257 | 288 | 292 | 293
    ) {
        sched.share_files(current, nr);
    }
    if sched.current == current && rsp == frame_rsp && sched.tasks[current].process.has_pending() {
        return sched.deliver_pending(unsafe { &mut *(rsp as *mut TrapFrame) });
    }
    rsp
}

fn linux_dispatch(sched: &mut Scheduler, frame_rsp: u64) -> u64 {
    let frame = unsafe { &mut *(frame_rsp as *mut TrapFrame) };
    let current = sched.current;
    let task = &mut sched.tasks[current];
    if !task.linux {
        frame.rax = (-38i64) as u64;
        return frame_rsp;
    }
    task.syscalls += 1;
    SYSCALLS.fetch_add(1, Ordering::Relaxed);
    if frame.rax == 0x4b03 {
        return compositor::exchange(sched, frame, frame_rsp);
    }
    if matches!(frame.rax, 19 | 20) {
        if let Some(end) = task
            .files
            .as_ref()
            .and_then(|files| files.io_end(frame.rdi, frame.rax == 20))
        {
            return sched.vectored_pipe_io(frame, end);
        }
        if let Some(h) = task
            .files
            .as_ref()
            .and_then(|files| files.local_handle(frame.rdi))
        {
            frame.rax = abi(filesystem::local_vectors(
                task.image.as_ref().unwrap(),
                &h,
                frame,
            ));
            return frame_rsp;
        }
        match filesystem::iovec(task.image.as_ref().unwrap(), frame) {
            Ok(true) => {}
            Ok(false) => {
                frame.rax = 0;
                return frame_rsp;
            }
            Err(e) => return set_error(frame, frame_rsp, e),
        }
    }
    if matches!(frame.rax, 1 | 16) && task.files.as_ref().is_some_and(|f| f.ai(frame.rdi)) {
        frame.rax = abi(gateway::io(task.pid, task.image.as_ref().unwrap(), frame));
        return frame_rsp;
    }
    if let Some(rsp) = sched.inet_call(frame) {
        return rsp;
    }
    if let Some(rsp) = sched.tty_call(frame) {
        return rsp;
    }
    let task = &mut sched.tasks[current];
    if matches!(frame.rax, 0 | 1) {
        if let Some(end) = task
            .files
            .as_ref()
            .and_then(|f| f.io_end(frame.rdi, frame.rax == 1))
        {
            return sched.pipe_io(frame, end);
        }
    }
    if matches!(frame.rax, 68..=71) {
        return sched.message_call(frame);
    }
    if let Some(value) = sched.filesystem(frame) {
        frame.rax = abi(value);
        return frame_rsp;
    }
    if let Some(rsp) = sched.process_call(frame) {
        return rsp;
    }
    let task = &mut sched.tasks[current];
    frame.rax = match frame.rax {
        // Only the immutable Monid client and the desktop's Nebius job
        // carry a provider grant. exec resets it. No caller-selected path.
        0x4b07 => abi(crate::home::with(|fs| {
            let provider = task.files.as_ref().and_then(|f| f.provider).ok_or(-13i64)?;
            let Some(key) = fs.provider_key(provider)? else { return Ok(0) };
            if frame.rsi < key.len() as u64 { return Err(-22); }
            task.image.as_ref().ok_or(-14i64)?.copy_to_user(frame.rdi, key).ok_or(-14i64)?;
            Ok(key.len() as i64)
        })),
        0x4b04 => abi(radio(task, frame)),
        0x4b05 => abi(play_pcm(task, frame, false)),
        0x4b08 => abi(play_pcm(task, frame, true)),
        318 => abi(random_bytes(task.image.as_ref().unwrap(), frame)),
        7 | 23 | 270 | 271 => return sched.poll_call(frame),
        16 => (-25i64) as u64,
        0 => abi(task.read_fd(frame.rdi, frame.rsi, frame.rdx)),
        1 if task.files.as_ref().is_some_and(|f| f.can_write(frame.rdi)) => task.write(
            frame.rsi,
            frame.rdx.min(MAX_WRITE as u64),
            task.files.as_ref().unwrap().stdio(frame.rdi) == Some(2),
        ),
        1 => vfs::EBADF as u64,

        3 => abi(sched.close_fd(frame.rdi)),
        22 => abi(sched.create_pipe(frame.rdi, 0)),
        293 => abi(sched.create_pipe(frame.rdi, frame.rsi)),
        8 => abi(task
            .files
            .as_mut()
            .unwrap()
            .seek(frame.rdi, frame.rsi as i64, frame.rdx)),

        9 => {
            if frame.r10 & 0x20 != 0 {
                task.image.as_ref().unwrap().mmap(frame.rdi, frame.rsi, frame.rdx, frame.r10, frame.r9)
            } else {
                match task.files.as_ref().and_then(|files| files.local_handle(frame.r8)) {
                    Some(handle) => task.image.as_ref().unwrap().mmap_file(frame.rdi, frame.rsi, frame.rdx, frame.r10, &handle, frame.r9),
                    None => vfs::EBADF as u64,
                }
            }
        }
        10 => task
            .image
            .as_ref()
            .unwrap()
            .mprotect(frame.rdi, frame.rsi, frame.rdx),
        28 => task
            .image
            .as_ref()
            .unwrap()
            .madvise(frame.rdi, frame.rsi, frame.rdx),
        11 => task.image.as_ref().unwrap().munmap(frame.rdi, frame.rsi),
        35 => {
            let mut spec = [0; 16];
            if !task
                .image
                .as_ref()
                .unwrap()
                .copy_from_user(frame.rdi, &mut spec)
            {
                return set_error(frame, frame_rsp, vfs::EFAULT);
            }
            let secs = i64::from_le_bytes(spec[..8].try_into().unwrap());
            let nanos = i64::from_le_bytes(spec[8..].try_into().unwrap());
            if secs < 0 || !(0..1_000_000_000).contains(&nanos) {
                return set_error(frame, frame_rsp, vfs::EINVAL);
            }
            let delay = (secs as u64)
                .saturating_mul(1000)
                .saturating_add((nanos as u64).div_ceil(1_000_000));
            frame.rax = 0;
            let until = pic_pit::uptime_ms().saturating_add(delay);
            return sched.switch(frame_rsp, TaskState::Sleeping(until));
        }
        39 => u64::from(task.process.group),
        60 | 231 => {
            task.exit_code = Some(frame.rdi as u8);
            if frame.rax == 231 {
                sched.exit_group();
            }
            return sched.exit(frame_rsp);
        }
        _ => (-38i64) as u64,
    };
    frame_rsp
}

fn play_pcm(task: &TaskSlot, f: &TrapFrame, stream: bool) -> Result<i64, i64> {
    let files = task.files.as_ref().ok_or(-1i64)?;
    if !files.local || files.uid != 1000 || files.granted().is_some() {
        return Err(-1);
    }
    if stream && f.rsi == 0 {
        return crate::drivers::hda::stream_pcm(&[]).map(|n| n as i64).ok_or(-19);
    }
    if !(1..=48000).contains(&f.rsi) {
        return Err(vfs::EINVAL);
    }
    let mut data = alloc::vec![0;f.rsi as usize*4];
    if !task
        .image
        .as_ref()
        .ok_or(vfs::EFAULT)?
        .copy_from_user(f.rdi, &mut data)
    {
        return Err(vfs::EFAULT);
    }
    if stream {
        return crate::drivers::hda::stream_pcm(&data).map(|n| n as i64).ok_or(-19);
    }
    if !crate::drivers::hda::pcm(&data) {
        return Err(-19);
    }
    Ok(0)
}

fn radio(task: &TaskSlot, f: &TrapFrame) -> Result<i64, i64> {
    let files = task.files.as_ref().ok_or(-1i64)?;
    if !files.local || files.uid != 1000 || files.granted().is_some() {
        return Err(-1);
    }
    let img = task.image.as_ref().unwrap();
    let mut bytes = [0; 512];
    let data = &mut bytes[..f.rdx.min(512) as usize];
    if f.rdi == 2 && !img.copy_from_user(f.rsi, data) {
        return Err(vfs::EFAULT);
    }
    let n = crate::drivers::serial::radio_io(task.pid, f.rdi, data)?;
    if f.rdi == 1 {
        img.copy_to_user(f.rsi, &data[..n]).ok_or(vfs::EFAULT)?;
    }
    Ok(n as i64)
}

// Refuse to mint entropy from clocks, process IDs or deterministic PRNGs.
fn random_bytes(img: &UserImage, f: &TrapFrame) -> Result<i64, i64> {
    if f.rdx & !3 != 0 {
        return Err(vfs::EINVAL);
    }
    let mut bytes = [0; 256];
    let n = bytes.len().min(f.rsi as usize);
    fill_random(&mut bytes[..n])?;
    img.copy_to_user(f.rdi, &bytes[..n]).ok_or(vfs::EFAULT)?;
    Ok(n as i64)
}

pub(crate) fn fill_random(bytes: &mut [u8]) -> Result<(), i64> {
    if core::arch::x86_64::__cpuid(1).ecx & (1 << 30) == 0 {
        return Err(-19);
    }
    for chunk in bytes.chunks_mut(8) {
        let mut word = 0;
        if !(0..10).any(|_| unsafe { core::arch::x86_64::_rdrand64_step(&mut word) } == 1) {
            return Err(-11);
        }
        chunk.copy_from_slice(&word.to_le_bytes()[..chunk.len()]);
    }
    Ok(())
}

fn abi(result: Result<i64, i64>) -> u64 {
    result.unwrap_or_else(|errno| errno) as u64
}

fn set_error(frame: &mut TrapFrame, rsp: u64, error: i64) -> u64 {
    frame.rax = error as u64;
    rsp
}

pub(crate) fn resolve_fault(addr: u64, error: u64) -> bool {
    paging::handle_user_fault(addr, error)
}

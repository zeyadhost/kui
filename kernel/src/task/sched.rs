use alloc::{string::String, vec::Vec};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use spin::Mutex;

use super::user::{Program, UserImage};
use super::{ProcSnapshot, SYS_BEEP, SYS_EXIT, SYS_GETPID, SYS_TICKS, SYS_WRITE, SYS_YIELD};
use crate::arch::{
    gdt_idt::{self, TrapFrame},
    pic_pit,
};
use crate::mm::paging;

const MAX_TASKS: usize = 16;
const QUANTUM: u8 = 2;
const MAX_WRITE: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq)]
enum TaskState {
    Ready,
    Running,
    Exited,
}

impl TaskState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Running => "running",
            Self::Exited => "exited",
        }
    }
}

struct TaskSlot {
    pid: u32,
    name: String,
    ring: u8,
    state: TaskState,
    saved_rsp: u64,
    kernel_stack_top: u64,
    cr3: u64,
    ticks: u64,
    syscalls: u64,
    last_msg: String,
    image: Option<UserImage>,
}

impl TaskSlot {
    fn write(&mut self, ptr: u64, len: u64) -> u64 {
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

        // Spawn reserves enough space for even one replacement character per
        // input byte. IRQ/syscall paths must never acquire the kernel heap lock.
        self.last_msg.clear();
        for chunk in bytes.utf8_chunks() {
            self.last_msg.push_str(chunk.valid());
            if !chunk.invalid().is_empty() {
                self.last_msg.push(char::REPLACEMENT_CHARACTER);
            }
        }
        len
    }
}

struct Scheduler {
    tasks: Vec<TaskSlot>,
    current: usize,
    elapsed: u8,
    next_pid: Option<u32>,
    pending_reap: Option<usize>,
}

static SCHED: Mutex<Scheduler> = Mutex::new(Scheduler {
    tasks: Vec::new(),
    current: 0,
    elapsed: 0,
    next_pid: Some(1),
    pending_reap: None,
});
static SCHED_ACTIVE: AtomicBool = AtomicBool::new(false);
static SWITCHES: AtomicU64 = AtomicU64::new(0);
static SYSCALLS: AtomicU64 = AtomicU64::new(0);

impl Scheduler {
    fn spawn(&mut self, name: &str, program: Program) -> Option<u32> {
        self.reap();
        let index = self
            .tasks
            .iter()
            .position(|t| t.state == TaskState::Exited)
            .unwrap_or(self.tasks.len());
        if index >= MAX_TASKS {
            return None;
        }
        let pid = self.next_pid?;
        let mut task_name = String::new();
        task_name.try_reserve_exact(name.len()).ok()?;
        task_name.push_str(name);
        let mut msg = String::new();
        msg.try_reserve_exact(3 * MAX_WRITE).ok()?;
        let image = UserImage::new(program)?;
        let task = TaskSlot {
            pid,
            name: task_name,
            ring: 3,
            state: TaskState::Ready,
            saved_rsp: image.initial_frame(),
            kernel_stack_top: image.kernel_stack_top(),
            cr3: image.cr3(),
            ticks: 0,
            syscalls: 0,
            last_msg: msg,
            image: Some(image),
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
            .find(|&index| self.tasks[index].state == TaskState::Ready)
            .expect("no runnable compositor");
        self.current = next;
        let task = &mut self.tasks[next];
        task.state = TaskState::Running;
        if next != current {
            SWITCHES.fetch_add(1, Ordering::Relaxed);
            gdt_idt::set_tss_rsp0(task.kernel_stack_top);
            unsafe { paging::switch_cr3(task.cr3) };
        }
        task.saved_rsp
    }

    fn exit(&mut self, frame_rsp: u64) -> u64 {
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
        sched.tasks.reserve_exact(MAX_TASKS);
        let kernel_stack_top = gdt_idt::initial_rsp0();
        sched.tasks.push(TaskSlot {
            pid: 0,
            name: String::from("kui-compositor"),
            ring: 0,
            state: TaskState::Running,
            saved_rsp: 0,
            kernel_stack_top,
            cr3: paging::kernel_cr3(),
            ticks: 0,
            syscalls: 0,
            last_msg: String::new(),
            image: None,
        });
        gdt_idt::set_tss_rsp0(kernel_stack_top);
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

pub fn spawn_user_worker(name: &str) -> Option<u32> {
    if !SCHED_ACTIVE.load(Ordering::Acquire) {
        return None;
    }
    gdt_idt::without_interrupts(|| SCHED.lock().spawn(name, Program::Heartbeat))
}

pub fn kill_user(pid: u32) -> bool {
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        let Some(task) = sched
            .tasks
            .iter_mut()
            .find(|t| t.pid == pid && t.ring == 3 && t.state == TaskState::Ready)
        else {
            return false;
        };
        task.state = TaskState::Exited;
        drop(task.image.take());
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
                state: t.state.as_str(),
                ticks: t.ticks,
                syscalls: t.syscalls,
                last_msg: t.last_msg.clone(),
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
    sched.tasks[current].ticks += 1;
    sched.elapsed += 1;
    if sched.elapsed >= QUANTUM {
        sched.switch(frame_rsp, TaskState::Ready)
    } else {
        frame_rsp
    }
}

pub(crate) fn kill_current_and_switch(frame_rsp: u64) -> u64 {
    let mut sched = SCHED.lock();
    sched.reap();
    sched.exit(frame_rsp)
}

pub(crate) fn on_syscall(frame_rsp: u64) -> u64 {
    let frame = unsafe { &mut *(frame_rsp as *mut TrapFrame) };
    if frame.cs & 3 != 3 || !SCHED_ACTIVE.load(Ordering::Acquire) {
        frame.rax = (-1i64) as u64; // EPERM
        return frame_rsp;
    }
    let mut sched = SCHED.lock();
    sched.reap();
    let current = sched.current;
    let task = &mut sched.tasks[current];
    task.syscalls += 1;
    SYSCALLS.fetch_add(1, Ordering::Relaxed);
    frame.rax = match frame.rax {
        SYS_WRITE => task.write(frame.rdi, frame.rsi),
        SYS_YIELD => {
            frame.rax = 0;
            return sched.switch(frame_rsp, TaskState::Ready);
        }
        SYS_GETPID => u64::from(task.pid),
        SYS_TICKS => pic_pit::ticks(),
        SYS_BEEP => {
            crate::drivers::pcspeaker::play_tone(frame.rdi as u32, frame.rsi as u32);
            0
        }
        SYS_EXIT => return sched.exit(frame_rsp),
        _ => (-38i64) as u64, // ENOSYS
    };
    frame_rsp
}

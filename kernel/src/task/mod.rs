//! BSP round-robin scheduler and the built-in Ring-3 processes.
use alloc::string::String;

pub mod sched;
mod user;
mod stopwatch;
pub(crate) mod elf;
mod anonymous;

pub use sched::{context_switches, init, kill_user, snapshot, spawn_user_worker, total_syscalls};
pub use sched::{stopwatch_command, stopwatch_snapshot, stop_stopwatch};
pub use sched::{resume_stopwatch, take_stopwatch_fault, test_stopwatch_fault};
#[cfg(feature="selftest")]
pub use sched::spawn_job;
pub use sched::{take_job, Stage};
pub use sched::{run_pipeline, run_linux_with_file, run_linux, linux_snapshot, LINUX_INPUT_BYTES};

const SYS_WRITE: u64 = 1;
const SYS_YIELD: u64 = 2;
const SYS_GETPID: u64 = 3;
const SYS_TICKS: u64 = 4;
const SYS_BEEP: u64 = 5;
const SYS_MONOTONIC_MS: u64 = 6;
const SYS_STOPWATCH_COMMAND: u64 = 7;
const SYS_STOPWATCH_REPORT: u64 = 8;
const STOPWATCH_TEST_FAULT: u8 = 4;
const SYS_EXIT: u64 = 60;

#[derive(Clone, Debug)]
pub struct ProcSnapshot {
    pub pid: u32,
    pub name: String,
    pub ring: u8,
    pub state: &'static str,
    pub ticks: u64,
    pub syscalls: u64,
    pub last_msg: String,
}

// Boot-backed /bin entries shared by Terminal and execve.
pub(crate) const PROGRAMS: &[(&str, &[u8])] = &[
    ("dyncheck", b"dynamic-probe.elf"),
    ("supervise", b"linux-supervise.elf"),
    ("cat", b"linux-cat.elf"),
    ("echo", b"linux-echo.elf"),
    ("sleep", b"linux-sleep.elf"),
    ("words", b"linux-text.elf"),
    ("lines", b"linux-text.elf"),
    ("uppercase", b"linux-text.elf"),
    ("reverse", b"linux-text.elf"),
    ("demo", b"linux-demo.elf"),
];

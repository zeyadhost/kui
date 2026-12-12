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
    ("busybox", b"busybox.elf"),
    ("ash", b"busybox.elf"),
    ("awk", b"busybox.elf"),
    ("basename", b"busybox.elf"),
    ("chmod", b"busybox.elf"),
    ("cmp", b"busybox.elf"),
    ("cp", b"busybox.elf"),
    ("cut", b"busybox.elf"),
    ("date", b"busybox.elf"),
    ("diff", b"busybox.elf"),
    ("dirname", b"busybox.elf"),
    ("env", b"busybox.elf"),
    ("expr", b"busybox.elf"),
    ("false", b"busybox.elf"),
    ("find", b"busybox.elf"),
    ("grep", b"busybox.elf"),
    ("head", b"busybox.elf"),
    ("id", b"busybox.elf"),
    ("mkdir", b"busybox.elf"),
    ("ls", b"busybox.elf"),
    ("mv", b"busybox.elf"),
    ("printf", b"busybox.elf"),
    ("rm", b"busybox.elf"),
    ("rmdir", b"busybox.elf"),
    ("sed", b"busybox.elf"),
    ("sort", b"busybox.elf"),
    ("stat", b"busybox.elf"),
    ("tail", b"busybox.elf"),
    ("tee", b"busybox.elf"),
    ("test", b"busybox.elf"),
    ("touch", b"busybox.elf"),
    ("tr", b"busybox.elf"),
    ("true", b"busybox.elf"),
    ("uname", b"busybox.elf"),
    ("uniq", b"busybox.elf"),
    ("wc", b"busybox.elf"),
    ("whoami", b"busybox.elf"),
    ("xargs", b"busybox.elf"),
    ("yes", b"busybox.elf"),
    ("tcc", b"tcc.elf"),
    ("pkg", b"pkg.elf"),
    ("files", b"files.elf"),
    ("paint", b"paint.elf"),
    ("dyncheck", b"dynamic-probe.elf"),
    ("netcheck", b"linux-netcheck.elf"),
    ("edit", b"linux-edit.elf"),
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

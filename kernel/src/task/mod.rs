//! BSP round-robin scheduler and the built-in Ring-3 processes.
use alloc::string::String;

pub mod sched;
mod user;

pub use sched::{context_switches, init, kill_user, snapshot, spawn_user_worker, total_syscalls};

const SYS_WRITE: u64 = 1;
const SYS_YIELD: u64 = 2;
const SYS_GETPID: u64 = 3;
const SYS_TICKS: u64 = 4;
const SYS_BEEP: u64 = 5;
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

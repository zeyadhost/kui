//! Single-request ABI for the boot shell. Child ELFs do not inherit this capability.
use alloc::{string::String, vec::Vec};
pub const REQUEST: u64 = 0x4b01;
pub const WATCH: u64 = 1;
pub const PREPARE: u64 = 11;
pub const VOLUME: u64 = 12;
pub const COMMAND_END: u64 = 13;
pub const WAT: u64 = 14;
pub const LIST: u64 = 2;
pub const CD: u64 = 3;
pub const PS: u64 = 4;
pub const JOBS: u64 = 5;
pub const FG: u64 = 6;
pub const KILL: u64 = 7;
pub const CLEAR: u64 = 8;
pub const HISTORY: u64 = 9;
pub const BG: u64 = 10;
pub const MAX: usize = 1024;
pub const MAX_STAGES: usize = 16;
pub const MAX_LINE: usize = 768;
pub const MAX_ARGUMENT: usize = u8::MAX as usize;

#[derive(Default, Debug)]
pub struct Command {
    pub stages: Vec<Vec<String>>,
    pub input: Option<String>,
    pub output: Option<String>,
    pub background: bool,
    pub append: bool,
}

pub fn resolve(cwd: &str, path: &str) -> String {
    let mut parts = Vec::new();
    if !path.starts_with('/') {
        parts.extend(cwd.split('/').filter(|s| !s.is_empty()));
    }
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    alloc::format!("/{}", parts.join("/"))
}

// The terminal only needs a background flag and the already-running PIDs.
pub fn job(payload: &[u8]) -> Option<(bool, Vec<u32>)> {
    let (&flag, ids) = payload.split_first()?;
    if flag > 1 || ids.is_empty() || ids.len() > MAX_STAGES * 4 || ids.len() % 4 != 0 {
        return None;
    }
    let mut pids = Vec::new();
    for raw in ids.chunks_exact(4) {
        let pid = u32::from_le_bytes(raw.try_into().ok()?);
        if pid == 0 || pids.contains(&pid) {
            return None;
        }
        pids.push(pid);
    }
    Some((flag == 1, pids))
}

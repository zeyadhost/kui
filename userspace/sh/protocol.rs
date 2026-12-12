//! Single-request ABI for the boot shell. Child ELFs do not inherit this capability.
use alloc::{string::String, vec::Vec};
pub const REQUEST: u64 = 0x4b01;
pub const SPAWN: u64 = 1;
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

impl Command {
    // Each stage carries an argc, each string a one-byte length.
    #[allow(dead_code)]
    pub fn encode(&self) -> Vec<u8> {
        let mut v = alloc::vec![self.background as u8 | ((self.append as u8) << 1)];
        for s in [&self.input, &self.output] {
            let path = s.as_deref().unwrap_or("");
            v.push(path.len() as u8);
            v.extend_from_slice(path.as_bytes());
        }
        for stage in &self.stages {
            v.push(stage.len() as u8);
            for s in stage {
                v.push(s.len() as u8);
                v.extend_from_slice(s.as_bytes());
            }
        }
        v
    }

    #[allow(dead_code)]
    pub fn decode(mut b: &[u8]) -> Option<Self> {
        fn string(b: &mut &[u8]) -> Option<String> {
            let n = *b.first()? as usize;
            let bytes = b.get(1..=n)?;
            if !bytes.iter().all(|c| (32..127).contains(c)) {
                return None;
            }
            *b = &b[1 + n..];
            String::from_utf8(bytes.to_vec()).ok()
        }
        if b.len() > MAX || *b.first()? > 3 {
            return None;
        }
        let background = b[0] & 1 != 0;
        let append = b[0] & 2 != 0;
        b = &b[1..];
        let mut path = || string(&mut b).map(|s| (!s.is_empty()).then_some(s));
        let mut c = Self {
            background,
            append,
            input: path()?,
            output: path()?,
            stages: Vec::new(),
        };
        if append && c.output.is_none() {
            return None;
        }
        while !b.is_empty() {
            let n = b[0];
            b = &b[1..];
            if !(1..=8).contains(&n) || c.stages.len() == MAX_STAGES {
                return None;
            }
            let args = (0..n).map(|_| string(&mut b)).collect::<Option<Vec<_>>>()?;
            if args[0].is_empty() {
                return None;
            }
            c.stages.push(args);
        }
        (!c.stages.is_empty()).then_some(c)
    }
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

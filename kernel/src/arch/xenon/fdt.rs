//! Minimal zero-allocation Flattened Device Tree (FDT v17) parser for XeLL handoff.
//!
//! Kept free of target-specific instructions so host unit tests in `openui-core/tests/`
//! validate the real parser directly.

pub const FDT_MAGIC: u32 = 0xD00D_FEED;
const FDT_BEGIN_NODE: u32 = 1;
const FDT_END_NODE: u32 = 2;
const FDT_PROP: u32 = 3;
const FDT_NOP: u32 = 4;
const FDT_END: u32 = 9;
const HEADER_SIZE: usize = 40;
const MAX_DTB_SIZE: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceTreeInfo {
    pub total_size: u32,
    pub mem_base: u64,
    pub mem_size: u64,
    pub cpu_count: u32,
    pub timebase_hz: u32,
    initrd_start: u64,
    initrd_end: u64,
    model: [u8; 64],
    model_len: usize,
    bootargs: [u8; 256],
    bootargs_len: usize,
}

impl DeviceTreeInfo {
    pub const fn empty() -> Self {
        Self {
            total_size: 0,
            mem_base: 0,
            mem_size: 0,
            cpu_count: 0,
            timebase_hz: 0,
            initrd_start: 0,
            initrd_end: 0,
            model: [0; 64],
            model_len: 0,
            bootargs: [0; 256],
            bootargs_len: 0,
        }
    }

    /// XeLL 0.993 and newer libxenon use two known relocation addresses.
    /// Both are above the heap. Reject other pointers and truncated modules.
    pub fn icon_module(&self, bytes: usize) -> Option<usize> {
        (matches!(self.initrd_start, 0x05fe_0000 | 0x0600_0000)
            && self.initrd_end == self.initrd_start.checked_add(bytes as u64)?
            && self.mem_base == 0
            && self.mem_size >= self.initrd_end)
            .then_some(self.initrd_start as usize)
    }

    pub fn model(&self) -> &str {
        core::str::from_utf8(&self.model[..self.model_len]).unwrap_or("unknown")
    }

    pub fn bootargs(&self) -> &str {
        core::str::from_utf8(&self.bootargs[..self.bootargs_len]).unwrap_or("")
    }

    pub fn has_bootarg(&self, wanted: &str) -> bool {
        self.bootargs()
            .split_ascii_whitespace()
            .any(|arg| arg == wanted)
    }

    fn set_model(&mut self, raw: &[u8]) {
        let text = trim_cstr(raw);
        let n = text.len().min(self.model.len());
        self.model[..n].copy_from_slice(&text[..n]);
        self.model_len = n;
    }

    fn set_bootargs(&mut self, raw: &[u8]) {
        let text = trim_cstr(raw);
        let n = text.len().min(self.bootargs.len());
        self.bootargs[..n].copy_from_slice(&text[..n]);
        self.bootargs_len = n;
    }
}

fn read_be_u32(bytes: &[u8], off: usize) -> Option<u32> {
    let slice = bytes.get(off..off.checked_add(4)?)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_be_u64(bytes: &[u8], off: usize) -> Option<u64> {
    let slice = bytes.get(off..off.checked_add(8)?)?;
    Some(u64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn address(val: &[u8]) -> Option<u64> {
    match val.len() {
        4 => read_be_u32(val, 0).map(u64::from),
        8 => read_be_u64(val, 0),
        _ => None,
    }
}

fn trim_cstr(raw: &[u8]) -> &[u8] {
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    &raw[..end]
}

fn cstr_at(bytes: &[u8], start: usize) -> Option<(&[u8], usize)> {
    let rest = bytes.get(start..)?;
    let len = rest.iter().position(|&b| b == 0)?;
    Some((&rest[..len], start + len + 1))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NodeKind {
    Root,
    Chosen,
    Memory,
    Cpus,
    Cpu,
    Other,
}

/// Validates and parses an in-memory Flattened Device Tree blob.
pub fn parse(bytes: &[u8]) -> Option<DeviceTreeInfo> {
    if bytes.len() < HEADER_SIZE {
        return None;
    }
    if read_be_u32(bytes, 0)? != FDT_MAGIC {
        return None;
    }
    let total_size = read_be_u32(bytes, 4)? as usize;
    let off_dt_struct = read_be_u32(bytes, 8)? as usize;
    let off_dt_strings = read_be_u32(bytes, 12)? as usize;
    let size_dt_strings = read_be_u32(bytes, 32)? as usize;
    let size_dt_struct = read_be_u32(bytes, 36)? as usize;

    if total_size < HEADER_SIZE || total_size > bytes.len() || total_size > MAX_DTB_SIZE {
        return None;
    }
    let struct_end = off_dt_struct.checked_add(size_dt_struct)?;
    let strings_end = off_dt_strings.checked_add(size_dt_strings)?;
    if struct_end > total_size || strings_end > total_size || off_dt_struct % 4 != 0 {
        return None;
    }

    let dt_struct = &bytes[off_dt_struct..struct_end];
    let dt_strings = &bytes[off_dt_strings..strings_end];

    let mut info = DeviceTreeInfo::empty();
    info.total_size = total_size as u32;

    let mut addr_cells: u32 = 2;
    let mut size_cells: u32 = 1;
    let mut stack = [NodeKind::Other; 16];
    let mut depth: usize = 0;
    let mut pos: usize = 0;

    while pos + 4 <= dt_struct.len() {
        let token = read_be_u32(dt_struct, pos)?;
        pos += 4;
        match token {
            FDT_BEGIN_NODE => {
                let (name, after) = cstr_at(dt_struct, pos)?;
                pos = (after + 3) & !3;
                let parent = if depth == 0 {
                    None
                } else {
                    Some(stack[(depth - 1).min(stack.len() - 1)])
                };
                let kind = match (depth, parent) {
                    (0, _) => NodeKind::Root,
                    (1, Some(NodeKind::Root)) => {
                        if name == b"chosen" {
                            NodeKind::Chosen
                        } else if name == b"memory" || name.starts_with(b"memory@") {
                            NodeKind::Memory
                        } else if name == b"cpus" {
                            NodeKind::Cpus
                        } else {
                            NodeKind::Other
                        }
                    }
                    (2, Some(NodeKind::Cpus)) => {
                        if name == b"cpu" || name.starts_with(b"cpu@") || name.starts_with(b"PowerPC,") {
                            info.cpu_count = info.cpu_count.saturating_add(1);
                            NodeKind::Cpu
                        } else {
                            NodeKind::Other
                        }
                    }
                    _ => NodeKind::Other,
                };
                if depth < stack.len() {
                    stack[depth] = kind;
                }
                depth += 1;
            }
            FDT_END_NODE => {
                depth = depth.checked_sub(1)?;
            }
            FDT_PROP => {
                let len = read_be_u32(dt_struct, pos)? as usize;
                let nameoff = read_be_u32(dt_struct, pos + 4)? as usize;
                pos += 8;
                let val = dt_struct.get(pos..pos.checked_add(len)?)?;
                pos = (pos + len + 3) & !3;
                let (prop_name, _) = cstr_at(dt_strings, nameoff)?;
                let current = if depth > 0 && depth <= stack.len() {
                    stack[depth - 1]
                } else {
                    NodeKind::Other
                };
                match (current, prop_name) {
                    (NodeKind::Root, b"#address-cells") if val.len() == 4 => {
                        addr_cells = read_be_u32(val, 0)?.clamp(1, 2);
                    }
                    (NodeKind::Root, b"#size-cells") if val.len() == 4 => {
                        size_cells = read_be_u32(val, 0)?.clamp(1, 2);
                    }
                    (NodeKind::Root, b"model") => info.set_model(val),
                    (NodeKind::Chosen, b"linux,initrd-start") => {
                        info.initrd_start = address(val)?;
                    }
                    (NodeKind::Chosen, b"linux,initrd-end") => {
                        info.initrd_end = address(val)?;
                    }
                    (NodeKind::Chosen, b"bootargs") => info.set_bootargs(val),
                    (NodeKind::Memory, b"reg") => {
                        let ab = (addr_cells as usize) * 4;
                        let sb = (size_cells as usize) * 4;
                        if val.len() >= ab + sb {
                            let base = if addr_cells == 2 {
                                read_be_u64(val, 0)?
                            } else {
                                u64::from(read_be_u32(val, 0)?)
                            };
                            let size = if size_cells == 2 {
                                read_be_u64(val, ab)?
                            } else {
                                u64::from(read_be_u32(val, ab)?)
                            };
                            if size > info.mem_size {
                                info.mem_base = base;
                                info.mem_size = size;
                            }
                        }
                    }
                    (NodeKind::Cpu, b"timebase-frequency") => {
                        if val.len() == 4 {
                            info.timebase_hz = read_be_u32(val, 0)?;
                        } else if val.len() == 8 {
                            info.timebase_hz = read_be_u64(val, 0)? as u32;
                        }
                    }
                    (NodeKind::Other, b"device_type")
                        if depth == 3
                            && stack[1] == NodeKind::Cpus
                            && trim_cstr(val) == b"cpu" =>
                    {
                        stack[2] = NodeKind::Cpu;
                        info.cpu_count = info.cpu_count.saturating_add(1);
                    }
                    _ => {}
                }
            }
            FDT_NOP => {}
            FDT_END => return Some(info),
            _ => return None,
        }
    }
    None
}

/// Safely probes and parses an FDT passed by XeLL at a physical address.
#[cfg(target_arch = "powerpc64")]
pub unsafe fn from_ptr(ptr: usize) -> Option<DeviceTreeInfo> {
    if ptr < 0x100 || ptr >= 0x2000_0000 || ptr % 4 != 0 {
        return None;
    }
    let magic = core::ptr::read_volatile(ptr as *const u32);
    if magic != FDT_MAGIC {
        return None;
    }
    let total_size = core::ptr::read_volatile((ptr + 4) as *const u32) as usize;
    if !(HEADER_SIZE..=MAX_DTB_SIZE).contains(&total_size) {
        return None;
    }
    if ptr.checked_add(total_size)? > 0x2000_0000 {
        return None;
    }
    let slice = core::slice::from_raw_parts(ptr as *const u8, total_size);
    parse(slice)
}

//! Writable namespaces. Sector zero is owned by the disk selector. Commits
//! alternate slots, with a data flush before publishing a checksummed header.
extern crate alloc;
#[cfg(not(test))]
use crate::drivers::block;
use alloc::{format, string::String, sync::Arc, vec, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use spin::Mutex;

const DIR: u32 = 0o40000;
const FILE: u32 = 0o100000;
const MAX_NODES: usize = 256;
const MAX_BYTES: usize = 1024 * 1024;
pub type Result<T> = core::result::Result<T, i64>;
#[derive(Clone)]
pub struct Handle {
    id: u64,
    _lease: Arc<()>,
    flags: Arc<AtomicU64>,
    pub offset: Arc<AtomicU64>,
}
impl Handle {
    pub fn flags(&self) -> u64 {
        self.flags.load(Relaxed)
    }
    pub fn set_status(&self, bits: u64) {
        self.flags
            .store((self.flags() & !0xc00) | (bits & 0xc00), Relaxed);
    }
}
#[derive(Clone)]
struct Node {
    id: u64,
    path: String,
    mode: u32,
    uid: u32,
    gid: u32,
    data: Vec<u8>,
    asset: Option<&'static [u8]>,
    lease: Arc<()>,
}
impl Node {
    fn bytes(&self) -> &[u8] {
        self.asset.unwrap_or(&self.data)
    }
    fn dir(&self) -> bool {
        self.mode & DIR != 0
    }
    fn check(&self, uid: u32, bits: u32) -> Result<()> {
        let shift = if uid == self.uid {
            6
        } else if uid == self.gid {
            3
        } else {
            0
        };
        if uid == 0 || (self.mode >> shift) & bits == bits {
            Ok(())
        } else {
            Err(-13)
        }
    }
}
#[derive(Clone)]
pub struct Tree {
    nodes: Vec<Node>,
    next: u64,
    generation: u64,
    sectors: u64,
    mounted: bool,
    dirty: bool,
}
static FS: Mutex<Option<Tree>> = Mutex::new(None);
pub fn with<T>(f: impl FnOnce(&mut Tree) -> Result<T>) -> Result<T> {
    let run = || f(FS.lock().as_mut().ok_or(-19i64)?);
    #[cfg(not(test))]
    {
        crate::arch::gdt_idt::without_interrupts(run)
    }
    #[cfg(test)]
    {
        run()
    }
}
pub fn resolve(cwd: &str, path: &str) -> Result<String> {
    if path.is_empty() {
        return Err(-2);
    }
    let mut out = if path.starts_with('/') {
        String::new()
    } else {
        String::from(cwd.trim_end_matches('/'))
    };
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => out.truncate(out.rfind('/').unwrap_or(0)),
            _ => {
                if part.len() > 64 || part.bytes().any(|b| b < 32) {
                    return Err(-36);
                }
                out.push('/');
                out.push_str(part);
            }
        }
    }
    if out.len() >= 256 {
        return Err(-36);
    }
    if out.is_empty() {
        out.push('/')
    }
    Ok(out)
}
fn parent(s: &str) -> &str {
    match s.rsplit_once('/') {
        Some(("", _)) | None => "/",
        Some((p, _)) => p,
    }
}
pub fn writable(p: &str) -> bool {
    p.starts_with("/home/") || p.starts_with("/tmp/")
}
fn home(p: &str) -> bool {
    p == "/home" || p.starts_with("/home/")
}
impl Tree {
    pub fn new(sectors: u64) -> Self {
        let mut fs = Self {
            nodes: Vec::new(),
            next: 1,
            generation: 0,
            sectors,
            mounted: true,
            dirty: false,
        };
        for (p, mode, uid) in [
            ("/", 0o755, 0),
            ("/tmp", 0o777, 0),
            ("/home", 0o755, 1000),
            ("/bin", 0o555, 0),
            ("/data", 0o555, 0),
        ] {
            fs.insert(p, DIR | mode, uid);
        }
        fs
    }
    fn insert(&mut self, p: &str, mode: u32, uid: u32) -> usize {
        self.nodes.push(Node {
            id: self.next,
            path: p.into(),
            mode,
            uid,
            gid: uid,
            data: Vec::new(),
            asset: None,
            lease: Arc::new(()),
        });
        self.next += 1;
        self.nodes.len() - 1
    }
    // Boot files borrow immutable module bytes. Multiple BusyBox applets can
    // point to the same executable without copying it into the writable heap.
    fn publish(&mut self, p: &str, data: Option<&'static [u8]>, mode: u32) -> Result<()> {
        if resolve("/", p)? != p || writable(p) || p == "/" {
            return Err(-22);
        }
        for (pos, _) in p.match_indices('/').skip(1) {
            let dir = &p[..pos];
            if self.lookup(dir).is_err() {
                self.insert(dir, DIR | 0o555, 0);
            }
        }
        if self.lookup(p).is_ok() {
            return Err(-17);
        }
        let i = self.insert(p, mode, 0);
        self.nodes[i].asset = data;
        Ok(())
    }
    #[cfg(not(test))]
    pub fn attach_data(&mut self, disk: &'static crate::drivers::data::Volume) -> Result<()> {
        for d in disk.directories() {
            self.publish(&format!("/data/{d}"), None, DIR | 0o555)?;
        }
        for name in disk.entries() {
            let p = format!("/data/{name}");
            if let Ok(file) = disk.grant(&p) {
                self.publish(&p, Some(file.bytes), FILE | 0o444)?;
            }
        }
        Ok(())
    }
    fn sdk(&mut self, mut b: &'static [u8]) -> Result<()> {
        while !b.is_empty() {
            let hdr = b.get(..6).ok_or(-5i64)?;
            let plen = u16::from_le_bytes(hdr[..2].try_into().unwrap()) as usize;
            let size = u32::from_le_bytes(hdr[2..].try_into().unwrap()) as usize;
            let p = core::str::from_utf8(b.get(6..6 + plen).ok_or(-5i64)?).map_err(|_| -5i64)?;
            if !p.starts_with("/usr/") || self.nodes.len() > 1024 {
                return Err(-5);
            }
            let data = b.get(6 + plen..6 + plen + size).ok_or(-5i64)?;
            self.publish(p, Some(data), FILE | 0o444)?;
            b = &b[6 + plen + size..];
        }
        Ok(())
    }
    fn lookup(&self, p: &str) -> Result<usize> {
        if !self.mounted && home(p) {
            return Err(-19);
        }
        self.nodes
            .iter()
            .position(|n| n.path == p && !p.is_empty())
            .ok_or(-2)
    }
    fn index(&self, h: &Handle) -> Result<usize> {
        self.nodes.iter().position(|n| n.id == h.id).ok_or(-9)
    }
    fn traverse(&self, path: &str, uid: u32) -> Result<()> {
        let mut p = parent(path);
        while p != "/" {
            let n = &self.nodes[self.lookup(p)?];
            if !n.dir() {
                return Err(-20);
            }
            n.check(uid, 1)?;
            p = parent(p);
        }
        Ok(())
    }
    fn space(&self, persistent: bool, extra: usize) -> Result<()> {
        let used: usize = self
            .nodes
            .iter()
            .filter(|n| (writable(&n.path) || n.path.is_empty()) && home(&n.path) == persistent)
            .map(|n| n.data.len() + n.path.len() + 20)
            .sum();
        let limit = if persistent {
            self.limit()
        } else {
            2 * MAX_BYTES
        };
        if used + extra > limit {
            Err(-28)
        } else {
            Ok(())
        }
    }
    fn create(&mut self, p: &str, mode: u32, uid: u32) -> Result<usize> {
        if !writable(p) {
            return Err(-30);
        }
        self.traverse(p, uid)?;
        self.nodes[self.lookup(parent(p))?].check(uid, 3)?;
        if self.lookup(p).is_ok() {
            return Err(-17);
        }
        self.nodes
            .retain(|n| !n.path.is_empty() || Arc::strong_count(&n.lease) > 1);
        if self
            .nodes
            .iter()
            .filter(|n| writable(&n.path) || n.path.is_empty())
            .count()
            >= MAX_NODES
        {
            return Err(-28);
        }
        self.space(home(p), 20 + p.len())?;
        self.dirty |= home(p);
        Ok(self.insert(p, mode, uid))
    }
    pub fn mkdir(&mut self, p: &str, mode: u32, uid: u32) -> Result<()> {
        self.create(p, DIR | (mode & 0o777), uid)?;
        Ok(())
    }
    pub fn open(&mut self, p: &str, flags: u64, mode: u32, uid: u32) -> Result<Handle> {
        self.traverse(p, uid)?;
        let access = flags & 3;
        if !writable(p) && (access != 0 || flags & 512 != 0) {
            return Err(-30);
        }
        if access == 3 {
            return Err(-22);
        }
        let create = flags & 64 != 0;
        let idx = match self.lookup(p) {
            Ok(i) => {
                if create && flags & 128 != 0 {
                    return Err(-17);
                }
                let n = &self.nodes[i];
                if n.dir() && (access != 0 || flags & 512 != 0) {
                    return Err(-21);
                }
                if !n.dir() && flags & 65536 != 0 {
                    return Err(-20);
                }
                n.check(uid, [4, 2, 6][access as usize])?;
                i
            }
            Err(-2) if create && flags & 65536 == 0 => {
                self.create(p, FILE | (mode & 0o777), uid)?
            }
            Err(e) => return Err(e),
        };
        let n = &mut self.nodes[idx];
        if flags & 512 != 0 && access != 0 {
            n.data.clear();
            self.dirty |= home(p)
        }
        Ok(Handle {
            id: n.id,
            _lease: n.lease.clone(),
            flags: Arc::new(AtomicU64::new(flags & !0x802c0)),
            offset: Arc::new(AtomicU64::new(0)),
        })
    }
    pub fn path(&self, h: &Handle) -> Result<String> {
        Ok(self.nodes[self.index(h)?].path.clone())
    }
    pub fn metadata(&self, h: &Handle) -> Result<(u64, u32, u32, u32, usize)> {
        let n = &self.nodes[self.index(h)?];
        Ok((n.id, n.mode, n.uid, n.gid, n.bytes().len()))
    }
    pub fn stat(&self, p: &str, uid: u32) -> Result<(u64, u32, u32, u32, usize)> {
        self.traverse(p, uid)?;
        let n = &self.nodes[self.lookup(p)?];
        Ok((n.id, n.mode, n.uid, n.gid, n.bytes().len()))
    }
    pub fn chmod(&mut self, p: &str, mode: u32, uid: u32) -> Result<()> {
        self.traverse(p, uid)?;
        if !writable(p) {
            return Err(-30);
        }
        let i = self.lookup(p)?;
        let n = &mut self.nodes[i];
        if uid != 0 && uid != n.uid {
            return Err(-1);
        }
        n.mode = (n.mode & !0o777) | (mode & 0o777);
        self.dirty |= home(p);
        Ok(())
    }
    pub fn list(&self, p: &str, uid: u32) -> Result<Vec<(String, u64, bool)>> {
        self.traverse(p, uid)?;
        let dir = &self.nodes[self.lookup(p)?];
        if !dir.dir() {
            return Err(-20);
        }
        dir.check(uid, 5)?;
        let mut items: Vec<_> = self
            .nodes
            .iter()
            .filter(|n| {
                !n.path.is_empty()
                    && n.path != "/"
                    && parent(&n.path) == p
                    && (self.mounted || !home(&n.path))
            })
            .map(|n| {
                (
                    String::from(n.path.rsplit('/').next().unwrap()),
                    n.id,
                    n.dir(),
                )
            })
            .collect();
        items.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(items)
    }
    pub fn read(&self, h: &Handle, count: usize, copy: impl FnOnce(&[u8]) -> bool) -> Result<i64> {
        let n = &self.nodes[self.index(h)?];
        if h.flags() & 3 == 1 {
            return Err(-9);
        }
        if n.dir() {
            return Err(-21);
        }
        let bytes = n
            .bytes()
            .get(h.offset.load(Relaxed) as usize..)
            .unwrap_or_default();
        let len = count.min(bytes.len());
        if len > 0 && !copy(&bytes[..len]) {
            return Err(-14);
        }
        h.offset.fetch_add(len as u64, Relaxed);
        Ok(len as i64)
    }
    fn resize(&mut self, i: usize, end: usize) -> Result<()> {
        if end > MAX_BYTES {
            return Err(-27);
        }
        let persistent = home(&self.nodes[i].path);
        if end > self.nodes[i].data.len() {
            let extra = end - self.nodes[i].data.len();
            self.space(persistent, extra)?;
            self.nodes[i].data.try_reserve(extra).map_err(|_| -12i64)?;
        }
        self.nodes[i].data.resize(end, 0);
        self.dirty |= persistent;
        Ok(())
    }
    pub fn truncate(&mut self, h: &Handle, end: usize) -> Result<()> {
        if h.flags() & 3 == 0 {
            return Err(-9);
        }
        self.resize(self.index(h)?, end)
    }
    pub fn write(&mut self, h: &Handle, bytes: &[u8]) -> Result<i64> {
        if h.flags() & 3 == 0 {
            return Err(-9);
        }
        if bytes.is_empty() {
            return Ok(0);
        }
        let i = self.index(h)?;
        let n = &self.nodes[i];
        let pos = if h.flags() & 1024 != 0 {
            n.data.len()
        } else {
            h.offset.load(Relaxed) as usize
        };
        let end = pos.checked_add(bytes.len()).ok_or(-27i64)?;
        self.resize(i, end.max(n.data.len()))?;
        self.nodes[i].data[pos..end].copy_from_slice(bytes);
        h.offset.store(end as u64, Relaxed);
        Ok(bytes.len() as i64)
    }
    pub fn executable(&self, p: &str, uid: u32) -> Result<alloc::borrow::Cow<'static, [u8]>> {
        self.traverse(p, uid)?;
        let node = &self.nodes[self.lookup(p)?];
        if node.dir() {
            return Err(-13);
        }
        node.check(uid, 1)?;
        Ok(match node.asset {
            Some(bytes) => alloc::borrow::Cow::Borrowed(bytes),
            None => alloc::borrow::Cow::Owned(node.data.clone()),
        })
    }
    pub fn bytes(&self, p: &str, uid: u32, exec: bool) -> Result<Vec<u8>> {
        self.traverse(p, uid)?;
        let n = &self.nodes[self.lookup(p)?];
        if n.dir() {
            return Err(-21);
        }
        n.check(uid, if exec { 1 } else { 4 })?;
        Ok(n.bytes().to_vec())
    }
    pub fn remove(&mut self, p: &str, dir: bool, uid: u32) -> Result<()> {
        if !writable(p) {
            return Err(-30);
        }
        self.traverse(p, uid)?;
        self.nodes[self.lookup(parent(p))?].check(uid, 3)?;
        let i = self.lookup(p)?;
        // The shared scratch directory has sticky-directory semantics.
        if parent(p) == "/tmp" && uid != 0 && self.nodes[i].uid != uid {
            return Err(-1);
        }
        if self.nodes[i].dir() != dir {
            return Err(if dir { -20 } else { -21 });
        }
        if dir && self.nodes.iter().any(|n| parent(&n.path) == p) {
            return Err(-39);
        }
        self.nodes[i].path.clear();
        if Arc::strong_count(&self.nodes[i].lease) == 1 {
            self.nodes.remove(i);
        }
        self.dirty |= home(p);
        Ok(())
    }
    pub fn rename(&mut self, p: &str, to: &str, uid: u32) -> Result<()> {
        if !writable(p) || !writable(to) || home(p) != home(to) {
            return Err(-18);
        }
        self.traverse(p, uid)?;
        self.traverse(to, uid)?;
        self.nodes[self.lookup(parent(p))?].check(uid, 3)?;
        self.nodes[self.lookup(parent(to))?].check(uid, 3)?;
        let node = &self.nodes[self.lookup(p)?];
        if parent(p) == "/tmp" && uid != 0 && node.uid != uid {
            return Err(-1);
        }
        let dir = node.dir();
        if p == to {
            return Ok(());
        }
        let prefix = format!("{p}/");
        if to.starts_with(&prefix) {
            return Err(-22);
        }
        if self
            .nodes
            .iter()
            .any(|n| n.path.starts_with(&prefix) && n.path.len() + to.len() - p.len() >= 256)
        {
            return Err(-36);
        }
        let delta = to.len().saturating_sub(p.len());
        if delta != 0 {
            let children = self
                .nodes
                .iter()
                .filter(|n| n.path.starts_with(&prefix))
                .count();
            self.space(home(p), delta * (children + 1))?;
        }
        if self.lookup(to).is_ok() {
            self.remove(to, dir, uid)?
        }
        for n in &mut self.nodes {
            if n.path == p || n.path.starts_with(&prefix) {
                n.path.replace_range(..p.len(), to)
            }
        }
        self.dirty |= home(p);
        Ok(())
    }
    fn limit(&self) -> usize {
        if self.sectors == 0 {
            2 * MAX_BYTES
        } else {
            (((self.sectors - 1) / 2 - 1).min(8192) as usize) * 512
        }
    }
    fn encode(&self) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        for n in self.nodes.iter().filter(|n| n.path.starts_with("/home/")) {
            if bytes.len() + 20 + n.path.len() + n.data.len() > self.limit() {
                return Err(-28);
            }
            for word in [
                n.mode,
                n.uid,
                n.gid,
                n.path.len() as u32,
                n.data.len() as u32,
            ] {
                bytes.extend_from_slice(&word.to_le_bytes())
            }
            bytes.extend_from_slice(n.path.as_bytes());
            bytes.extend_from_slice(&n.data);
        }
        Ok(bytes)
    }
    fn decode(payload: &[u8], sectors: u64, generation: u64) -> Result<Self> {
        let mut fs = Tree::new(sectors);
        let mut tail = payload;
        while !tail.is_empty() {
            if tail.len() < 20 || fs.nodes.len() >= MAX_NODES + 5 {
                return Err(-5);
            }
            let word =
                |offset: usize| u32::from_le_bytes(tail[offset..offset + 4].try_into().unwrap());
            let (mode, uid, gid, p, n) = (
                word(0),
                word(4),
                word(8),
                word(12) as usize,
                word(16) as usize,
            );
            if p >= 256
                || n > MAX_BYTES
                || 20 + p + n > tail.len()
                || !matches!(mode & !0o777, FILE | DIR)
                || mode & DIR != 0 && n != 0
            {
                return Err(-5);
            }
            let path = core::str::from_utf8(&tail[20..20 + p]).map_err(|_| -5i64)?;
            if !path.starts_with("/home/") || resolve("/", path)? != path || fs.lookup(path).is_ok()
            {
                return Err(-5);
            }
            let i = fs.insert(path, mode, uid);
            fs.nodes[i].gid = gid;
            fs.nodes[i]
                .data
                .extend_from_slice(&tail[20 + p..20 + p + n]);
            tail = &tail[20 + p + n..];
        }
        for n in &fs.nodes {
            fs.traverse(&n.path, 0)?
        }
        fs.generation = generation;
        Ok(fs)
    }
    pub fn sync(&mut self) -> Result<()> {
        if !self.dirty || self.sectors == 0 {
            return Ok(());
        }
        let mut bytes = self.encode()?;
        let generation = self.generation.checked_add(1).ok_or(-5i64)?;
        let mut header = [0; 512];
        header[..8].copy_from_slice(b"KUIHOME1");
        header[8..16].copy_from_slice(&generation.to_le_bytes());
        header[16..20].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        let checksum = crc(&header[..20], &bytes);
        header[20..24].copy_from_slice(&checksum.to_le_bytes());
        bytes.resize(bytes.len().next_multiple_of(512), 0);
        let start = 1 + (generation % 2) * ((self.sectors - 1) / 2);
        if (!bytes.is_empty() && !block::write_many(start + 1, &bytes))
            || !block::flush()
            || !block::write(start, &header)
            || !block::flush()
        {
            return Err(-5);
        }
        self.generation = generation;
        self.dirty = false;
        Ok(())
    }
    fn load(sectors: u64) -> Result<Self> {
        let mut best = None;
        let mut blank = true;
        for slot in 0..2 {
            let lba = 1 + slot * ((sectors - 1) / 2);
            let mut h = [0; 512];
            if !block::read(lba, &mut h) {
                return Err(-5);
            }
            blank &= h.iter().all(|&b| b == 0);
            if &h[..8] != b"KUIHOME1" {
                continue;
            }
            let g = u64::from_le_bytes(h[8..16].try_into().unwrap());
            let n = u32::from_le_bytes(h[16..20].try_into().unwrap()) as usize;
            if g == 0 || g % 2 != slot || n > Tree::new(sectors).limit() {
                continue;
            }
            let mut bytes = vec![0; n.next_multiple_of(512)];
            if n != 0 && !block::read_many(lba + 1, &mut bytes) {
                return Err(-5);
            }
            if crc(&h[..20], &bytes[..n]).to_le_bytes() != h[20..24] {
                continue;
            }
            if let Ok(fs) = Self::decode(&bytes[..n], sectors, g) {
                if best.as_ref().is_none_or(|old: &Tree| old.generation < g) {
                    best = Some(fs)
                }
            }
        }
        if blank {
            Ok(Self::new(sectors))
        } else {
            best.ok_or(-5)
        }
    }
    pub fn mount(&mut self, enable: bool) -> Result<()> {
        if self.sectors == 0 {
            return Err(-19);
        }
        if enable == self.mounted {
            return Err(-16);
        }
        if enable {
            let fresh = Self::load(self.sectors)?;
            self.nodes.retain(|n| !home(&n.path));
            for mut node in fresh.nodes.into_iter().filter(|n| home(&n.path)) {
                node.id = self.next;
                self.next += 1;
                self.nodes.push(node);
            }
            self.generation = fresh.generation;
        } else {
            if self
                .nodes
                .iter()
                .any(|n| home(&n.path) && Arc::strong_count(&n.lease) > 1)
            {
                return Err(-16);
            }
            self.sync()?;
        }
        self.mounted = enable;
        Ok(())
    }
    pub fn status(&self) -> &'static str {
        if !self.mounted {
            "offline"
        } else if self.sectors == 0 {
            "RAM only"
        } else {
            "persistent"
        }
    }
}
pub(crate) fn crc(h: &[u8], payload: &[u8]) -> u32 {
    let mut c = !0u32;
    for b in h.iter().chain(payload) {
        c ^= *b as u32;
        for _ in 0..8 {
            c = (c >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(c & 1))
        }
    }
    !c
}
#[cfg(not(test))]
pub fn init() {
    let mut tree = match block::capacity() {
        None => Tree::new(0),
        Some(sectors) => Tree::load(sectors).unwrap_or_else(|_| {
            let mut fs = Tree::new(sectors);
            fs.mounted = false;
            fs
        }),
    };
    let imports = block::imports();
    if !imports.is_empty() {
        tree.insert("/media", DIR | 0o555, 0);
        for (p, bytes) in imports {
            let idx = tree.insert(
                &p,
                if bytes.is_some() {
                    FILE | 0o444
                } else {
                    DIR | 0o555
                },
                0,
            );
            if let Some(bytes) = bytes {
                tree.nodes[idx].data = bytes;
            }
        }
    }
    if let Some(b) = crate::boot_asset(b"sdk.bin") {
        if tree.sdk(b).is_err() {
            crate::serial_println!("[sdk] invalid archive")
        }
    }
    if let Some(bin) = crate::boot_asset(b"bin.tar").and_then(crate::bin_volume::mount) {
        crate::serial_println!("[vfs] /bin mounted read-only ({} entries)", bin.len());
        for (name, bytes) in bin {
            tree.publish(&format!("/bin/{name}"), Some(bytes), FILE | 0o555)
                .expect("validated /bin entry");
        }
    } else {
        crate::serial_println!("[vfs] missing or invalid /bin archive");
    }
    for &(path, bytes) in &[
        (
            "/etc/passwd",
            b"kui:x:1000:1000:kui:/home:/bin/ash\nguest:x:1001:1001:Guest:/tmp:/bin/ash\n"
                as &[u8],
        ),
        ("/etc/group", b"kui:x:1000:\nguest:x:1001:\n"),
    ] {
        let _ = tree.publish(path, Some(bytes), FILE | 0o444);
    }
    crate::serial_println!("[home] {} generation={}", tree.status(), tree.generation);
    *FS.lock() = Some(tree);
}
#[cfg(test)]
mod block {
    use std::cell::{Cell, RefCell};
    std::thread_local! {
        static IMAGE: RefCell<Vec<u8>> = RefCell::new(vec![0; 4096 * 512]);
        static FAIL_AT: Cell<usize> = const { Cell::new(0) };
    }
    pub fn fail_at(step: usize) {
        FAIL_AT.set(step);
    }
    fn failed() -> bool {
        let left = FAIL_AT.get();
        FAIL_AT.set(left.saturating_sub(1));
        left == 1
    }
    pub fn read(l: u64, b: &mut [u8; 512]) -> bool {
        read_many(l, b)
    }
    pub fn read_many(l: u64, b: &mut [u8]) -> bool {
        let s = l as usize * 512;
        IMAGE.with(|d| b.copy_from_slice(&d.borrow()[s..s + b.len()]));
        true
    }
    pub fn write(l: u64, b: &[u8; 512]) -> bool {
        write_many(l, b)
    }
    pub fn write_many(l: u64, b: &[u8]) -> bool {
        if failed() {
            return false;
        }
        let s = l as usize * 512;
        assert!(l > 0);
        IMAGE.with(|d| d.borrow_mut()[s..s + b.len()].copy_from_slice(b));
        true
    }
    pub fn flush() -> bool {
        !failed()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn journal_replays_last_intact_snapshot() {
        let mut fs = Tree::load(4096).unwrap();
        fs.mkdir("/home/docs", 0o700, 1000).unwrap();
        let f = fs.open("/home/docs/note", 66, 0o600, 1000).unwrap();
        fs.write(&f, b"one").unwrap();
        fs.sync().unwrap();
        fs.write(&f, b"two").unwrap();
        fs.sync().unwrap();
        let restored = Tree::load(4096).unwrap();
        assert_eq!(
            restored.bytes("/home/docs/note", 1000, false).unwrap(),
            b"onetwo"
        );
        block::write(2, &[0; 512]);
        let old = Tree::load(4096).unwrap();
        assert_eq!(old.bytes("/home/docs/note", 1000, false).unwrap(), b"one");
        assert_eq!(old.bytes("/home/docs/note", 1001, false), Err(-13));
        assert_eq!(fs.mount(false), Err(-16));
        drop(f);
        fs.mount(false).unwrap();
        assert!(fs.list("/home", 1000).is_err());
        fs.mount(true).unwrap();
        assert_eq!(fs.generation, 1);
    }
    #[test]
    fn failed_commits_keep_an_intact_snapshot_and_can_retry() {
        let mut fs = Tree::new(4096);
        let f = fs.open("/home/log", 65, 0o600, 1000).unwrap();
        fs.write(&f, b"A").unwrap();
        fs.sync().unwrap();
        // Payload, data barrier, commit header, header barrier. The last
        // failure may leave the new header visible despite reporting EIO.
        for step in 1..=4 {
            let old = fs.bytes("/home/log", 1000, false).unwrap();
            let generation = fs.generation;
            fs.write(&f, b"B").unwrap();
            let new = fs.bytes("/home/log", 1000, false).unwrap();
            block::fail_at(step);
            assert_eq!(fs.sync(), Err(-5));
            assert_eq!(fs.generation, generation);
            assert!(fs.dirty);
            let restored = Tree::load(4096)
                .unwrap()
                .bytes("/home/log", 1000, false)
                .unwrap();
            assert!(restored == old || (step == 4 && restored == new));
            fs.sync().unwrap();
            assert_eq!(fs.generation, generation + 1);
            assert_eq!(
                Tree::load(4096)
                    .unwrap()
                    .bytes("/home/log", 1000, false)
                    .unwrap(),
                new
            );
        }
    }
    #[test]
    fn guest_cannot_remove_owner_files_or_alter_boot_assets() {
        let mut fs = Tree::new(0);
        fs.open("/tmp/private", 65, 0o600, 1000).unwrap();
        assert_eq!(fs.rename("/tmp/private", "/tmp/new", 1001), Err(-1));
        assert_eq!(fs.remove("/tmp/private", false, 1001), Err(-1));
        assert_eq!(fs.mkdir("/home/guest", 0o700, 1001), Err(-13));
        fs.publish("/usr/share/sample", Some(b"abc"), FILE | 0o444)
            .unwrap();
        assert!(fs.open("/usr/share/sample", 577, 0, 1000).is_err());
        assert_eq!(fs.bytes("/usr/share/sample", 1001, false).unwrap(), b"abc");
        assert!(fs.sdk(b"\x02\0\x01\0\0\0").is_err());
    }
    #[test]
    fn metadata_also_consumes_volume_space() {
        let mut fs = Tree::new(4096);
        let h = fs.open("/home/item", 65, 0o600, 1000).unwrap();
        fs.truncate(&h, fs.limit() - 20 - "/home/item".len())
            .unwrap();
        assert_eq!(fs.mkdir("/home/full", 0o755, 1000), Err(-28));
        assert_eq!(fs.rename("/home/item", "/home/longer", 1000), Err(-28));
        fs.sync().unwrap();
        assert_eq!(
            Tree::load(4096)
                .unwrap()
                .stat("/home/item", 1000)
                .unwrap()
                .4,
            fs.limit() - 30
        );
    }
    #[test]
    fn open_handle_survives_rename_and_unlink() {
        let mut fs = Tree::new(0);
        fs.mkdir("/tmp/a", 0o750, 1000).unwrap();
        let f = fs.open("/tmp/a/a", 66, 0o640, 1000).unwrap();
        fs.write(&f, b"data").unwrap();
        fs.rename("/tmp/a", "/tmp/b", 1000).unwrap();
        assert_eq!(fs.remove("/tmp/b", true, 1000), Err(-39));
        fs.remove("/tmp/b/a", false, 1000).unwrap();
        f.offset.store(0, Relaxed);
        assert_eq!(fs.read(&f, 4, |s| s == b"data"), Ok(4));
        assert_eq!(fs.stat("/tmp/b/a", 1000), Err(-2));
        assert_eq!(resolve("/tmp", "a/../../home").unwrap(), "/home");
    }
}

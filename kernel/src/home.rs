//! Writable namespaces. Sector zero is owned by the disk selector. Commits
//! alternate slots, with a data flush before publishing a checksummed header.
extern crate alloc;
#[path = "home/links.rs"]
mod links;
#[path = "home/mounts.rs"]
mod mounts;
#[path = "home/storage.rs"]
mod storage;
#[path = "home/vault.rs"]
mod vault;
pub use vault::MAX_RECORD;
#[path = "home/provider.rs"]
mod provider;
pub use provider::Provider;
use storage::{Page, PAGE};
const RECORD: usize = 48;
const SYMLINK: u32 = 0o120000;
pub type Metadata = (u64, u32, u32, u32, usize, [i64; 3], u64);
pub fn now() -> i64 {
    #[cfg(not(test))]
    {
        crate::drivers::rtc::unix_seconds().unwrap_or(0) as i64
    }
    #[cfg(test)]
    {
        1234567890
    }
}
#[cfg(not(test))]
use crate::drivers::block;
use alloc::{collections::BTreeMap, format, string::String, sync::Arc, vec, vec::Vec};
use core::cell::RefCell;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use spin::Mutex;

const DIR: u32 = 0o40000;
const FILE: u32 = 0o100000;
const MAX_NODES: usize = 8192;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const RAM_LIMIT: usize = 2 * 1024 * 1024;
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
    aliases: Vec<String>,
    times: [i64; 3],
    mode: u32,
    uid: u32,
    gid: u32,
    data: Vec<u8>,
    pages: [Vec<Option<Page>>; 2],
    // While backed by a committed slot, data holds just the inline tail.
    backing: Option<(usize, u64)>,
    // At most one clean read page per inode, shared by every link and fd.
    cache: Option<(usize, Vec<u8>)>,
    // Full pages modified since the last successful commit.
    patches: alloc::collections::BTreeMap<usize, Vec<u8>>,
    asset: Option<&'static [u8]>,
    lease: Arc<()>,
}
impl Node {
    fn bytes(&self) -> &[u8] {
        self.asset.unwrap_or(&self.data)
    }
    fn dir(&self) -> bool {
        // Compare the type bits exactly: a unix socket node is
        // 0o140000, which includes the 0o40000 bit numerically but is
        // not a directory for unlink/rebind or open purposes.
        self.mode & 0o170000 == DIR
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
    bindings: Vec<(String, String)>,
    nodes: Vec<Node>,
    // Positive lookup cache. Entries are validated before use because
    // writable-tree removals and renames can make an index stale.
    index_cache: RefCell<BTreeMap<String, usize>>,
    handle_cache: RefCell<BTreeMap<u64, usize>>,
    next: u64,
    generation: u64,
    legacy_slot: Option<usize>,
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
pub(crate) fn home(p: &str) -> bool {
    p == "/home" || p.starts_with("/home/")
}
impl Tree {
    pub fn new(sectors: u64) -> Self {
        let mut fs = Self {
            bindings: Vec::new(),
            nodes: Vec::new(),
            index_cache: RefCell::new(BTreeMap::new()),
            handle_cache: RefCell::new(BTreeMap::new()),
            next: 1,
            generation: 0,
            legacy_slot: None,
            sectors,
            mounted: true,
            dirty: false,
        };
        for (p, mode, uid) in [
            ("/", 0o755, 0),
            ("/tmp", 0o777, 0),
            ("/home", 0o755, 1000),
            ("/bin", 0o555, 0),
            ("/dev", 0o555, 0),
            ("/dev/pts", 0o555, 0),
            ("/proc", 0o555, 0),
            ("/proc/self", 0o555, 0),
            ("/proc/self/fd", 0o555, 0),
            ("/data", 0o555, 0),
        ] {
            fs.insert(p, DIR | mode, uid);
        }
        fs.insert("/dev/ai0", 0o20200, 0);
        fs.insert("/dev/tty", 0o20666, 0);
        for device in ["/dev/null", "/dev/zero"] {
            fs.insert(device, 0o20666, 0);
        }
        fs
    }
    fn insert(&mut self, p: &str, mode: u32, uid: u32) -> usize {
        self.nodes.push(Node {
            id: self.next,
            path: p.into(),
            aliases: Vec::new(),
            times: [if writable(p) { now() } else { 0 }; 3],
            mode,
            uid,
            gid: uid,
            data: Vec::new(),
            pages: Default::default(),
            backing: None,
            cache: None,
            patches: Default::default(),
            asset: None,
            lease: Arc::new(()),
        });
        self.next += 1;
        let i = self.nodes.len() - 1;
        if !p.is_empty() {
            self.index_cache.borrow_mut().insert(p.into(), i);
            self.handle_cache.borrow_mut().insert(self.nodes[i].id, i);
        }
        i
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
            if !p.starts_with("/usr/") || self.nodes.len() >= MAX_NODES {
                return Err(-5);
            }
            let data = b.get(6 + plen..6 + plen + size).ok_or(-5i64)?;
            let mode = if data.starts_with(b"\x7fELF") { 0o555 } else { 0o444 };
            self.publish(p, Some(data), FILE | mode)?;
            b = &b[6 + plen + size..];
        }
        Ok(())
    }
    fn lookup(&self, p: &str) -> Result<usize> {
        if !self.mounted && home(p) {
            return Err(-19);
        }
        if p.is_empty() {
            return Err(-2);
        }
        if let Some(&i) = self.index_cache.borrow().get(p) {
            if self
                .nodes
                .get(i)
                .is_some_and(|n| n.path == p || n.aliases.iter().any(|a| a == p))
            {
                return Ok(i);
            }
        }
        let i = self
            .nodes
            .iter()
            .position(|n| n.path == p || n.aliases.iter().any(|a| a == p))
            .ok_or(-2)?;
        self.index_cache.borrow_mut().insert(p.into(), i);
        Ok(i)
    }
    fn index(&self, h: &Handle) -> Result<usize> {
        if let Some(&i) = self.handle_cache.borrow().get(&h.id) {
            if self.nodes.get(i).is_some_and(|n| n.id == h.id) {
                return Ok(i);
            }
        }
        let i = self.nodes.iter().position(|n| n.id == h.id).ok_or(-9)?;
        self.handle_cache.borrow_mut().insert(h.id, i);
        Ok(i)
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
            .map(|n| n.record_len())
            .sum();
        let limit = if persistent { self.limit() } else { RAM_LIMIT };
        if used + extra > limit {
            Err(-28)
        } else {
            Ok(())
        }
    }
    pub fn create(&mut self, p: &str, mode: u32, uid: u32) -> Result<usize> {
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
        if self.entry_count() >= MAX_NODES {
            return Err(-28);
        }
        self.space(home(p), RECORD + p.len())?;
        self.dirty |= home(p);
        let d = self.lookup(parent(p))?;
        self.nodes[d].changed(true);
        Ok(self.insert(p, mode, uid))
    }
    pub fn mkdir(&mut self, p: &str, mode: u32, uid: u32) -> Result<()> {
        self.create(p, DIR | (mode & 0o777), uid)?;
        Ok(())
    }
    pub fn open(&mut self, p: &str, flags: u64, mode: u32, uid: u32) -> Result<Handle> {
        self.traverse(p, uid)?;
        let access = flags & 3;
        let device = matches!(p, "/dev/null" | "/dev/zero");
        if !device && !writable(p) && (access != 0 || flags & 512 != 0) {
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
                if n.mode & !0o777 == SYMLINK {
                    return Err(-40);
                }
                // A unix socket node is not a file: opening one is ENXIO
                // on Linux, so redirection or copy cannot silently treat
                // it as empty or write bytes no listener ever sees.
                if n.mode & 0o170000 == 0o140000 {
                    return Err(-6);
                }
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
        if !device && flags & 512 != 0 && access != 0 {
            n.backing = None;
            n.cache = None;
            n.patches.clear();
            n.data.clear();
            n.pages = Default::default();
            n.changed(true);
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
    pub fn metadata(&self, h: &Handle) -> Result<Metadata> {
        let n = &self.nodes[self.index(h)?];
        Ok(n.metadata())
    }
    // Capacity accounting follows the same writable-node rules as create().
    // Inodes are one shared fixed pool even though byte capacity is split.
    fn usage_at(&self, p: &str) -> Result<(u64, u64, u64, u64)> {
        if !home(p) && p != "/tmp" && !p.starts_with("/tmp/") {
            return Err(-19);
        }
        let persistent = home(p);
        let limit = if persistent { self.limit() } else { RAM_LIMIT };
        let used: usize = self
            .nodes
            .iter()
            .filter(|n| (writable(&n.path) || n.path.is_empty()) && home(&n.path) == persistent)
            .map(Node::record_len)
            .sum();
        let entries = self.entry_count().min(MAX_NODES) as u64;
        Ok((
            limit as u64,
            limit.saturating_sub(used) as u64,
            MAX_NODES as u64,
            (MAX_NODES as u64).saturating_sub(entries),
        ))
    }
    pub fn usage(&mut self, p: &str, uid: u32) -> Result<(u64, u64, u64, u64)> {
        self.stat(p, uid)?;
        self.usage_at(p)
    }
    pub fn usage_open(&self, p: &str) -> Result<(u64, u64, u64, u64)> {
        self.usage_at(p)
    }
    pub fn stat(&self, p: &str, uid: u32) -> Result<Metadata> {
        self.traverse(p, uid)?;
        let n = &self.nodes[self.lookup(p)?];
        Ok(n.metadata())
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
        n.changed(false);
        n.mode = (n.mode & !0o777) | (mode & 0o777);
        self.dirty |= home(p);
        Ok(())
    }
    pub fn list(&self, p: &str, uid: u32) -> Result<Vec<(String, u64, u8)>> {
        self.traverse(p, uid)?;
        let dir = &self.nodes[self.lookup(p)?];
        if !dir.dir() {
            return Err(-20);
        }
        dir.check(uid, 5)?;
        let mut items = Vec::new();
        for n in &self.nodes {
            for name in n.paths() {
                if !name.is_empty()
                    && name != "/"
                    && parent(name) == p
                    && (self.mounted || !home(name))
                {
                    items.push((
                        String::from(name.rsplit('/').next().unwrap()),
                        n.id,
                        (n.mode >> 12) as u8,
                    ));
                }
            }
        }
        items.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(items)
    }
    pub fn read(
        &mut self,
        h: &Handle,
        count: usize,
        copy: impl FnOnce(&[u8]) -> bool,
    ) -> Result<i64> {
        let index = self.index(h)?;
        let n = &mut self.nodes[index];
        if h.flags() & 3 == 1 {
            return Err(-9);
        }
        if n.dir() {
            return Err(-21);
        }
        if n.path == "/dev/zero" {
            static ZEROES: [u8; 4096] = [0; 4096];
            let count = count.min(ZEROES.len());
            return if count == 0 || copy(&ZEROES[..count]) {
                Ok(count as i64)
            } else {
                Err(-14)
            };
        }
        let pos = h.offset.load(Relaxed) as usize;
        let len = count.min(n.len().saturating_sub(pos));
        if len > 0 && !copy(&n.cached_range(pos, len)?) {
            return Err(-14);
        }
        if len > 0 && writable(&n.path) {
            let now = now();
            if n.times[0] <= n.times[1].max(n.times[2]) || now.saturating_sub(n.times[0]) >= 86400 {
                n.times[0] = now;
                self.dirty |= home(&n.path);
            }
        }
        h.offset.fetch_add(len as u64, Relaxed);
        Ok(len as i64)
    }
    fn edit(&mut self, i: usize, end: usize, pos: usize, bytes: &[u8]) -> Result<()> {
        if end > MAX_BYTES {
            return Err(-27);
        }
        let persistent = home(&self.nodes[i].path);
        let old = self.nodes[i].len();
        if end > old {
            self.space(persistent, end - old + (end / PAGE - old / PAGE) * 8)?;
        }
        let node = &mut self.nodes[i];
        if let Some((slot, _)) = node.backing {
            node.patch(slot, end, pos, bytes)?;
        } else {
            node.data
                .try_reserve(end.saturating_sub(old))
                .map_err(|_| -12i64)?;
            node.data.resize(end, 0);
            node.data[pos..pos + bytes.len()].copy_from_slice(bytes);
        }
        // Invalidate both copies of changed pages, even for same-size writes.
        for pages in &mut node.pages {
            pages.truncate(end / PAGE);
            let last = pages.len().min((pos + bytes.len()).div_ceil(PAGE));
            if !bytes.is_empty() && pos / PAGE < last {
                pages[pos / PAGE..last].fill(None);
            }
        }
        node.changed(true);
        self.dirty |= persistent;
        Ok(())
    }
    pub fn truncate(&mut self, h: &Handle, end: usize) -> Result<()> {
        if h.flags() & 3 == 0 {
            return Err(-9);
        }
        let i = self.index(h)?;
        if self.nodes[i].mode & !0o777 != FILE {
            return Err(-22);
        }
        self.edit(i, end, end, &[])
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
        if n.mode & !0o777 == 0o20000 {
            return Ok(bytes.len() as i64);
        }
        let pos = if h.flags() & 1024 != 0 {
            n.len()
        } else {
            h.offset.load(Relaxed) as usize
        };
        let end = pos.checked_add(bytes.len()).ok_or(-27i64)?;
        self.edit(i, end.max(n.len()), pos, bytes)?;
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
            None => alloc::borrow::Cow::Owned(node.range(0, node.len())?.into_owned()),
        })
    }
    pub fn bytes(&self, p: &str, uid: u32, exec: bool) -> Result<Vec<u8>> {
        self.traverse(p, uid)?;
        let n = &self.nodes[self.lookup(p)?];
        if n.dir() {
            return Err(-21);
        }
        n.check(uid, if exec { 1 } else { 4 })?;
        Ok(n.range(0, n.len())?.into_owned())
    }
    pub fn remove(&mut self, p: &str, dir: bool, uid: u32) -> Result<()> {
        let i = self.detach(p, dir, uid)?;
        self.reap(i);
        Ok(())
    }
    fn reap(&mut self, i: usize) {
        let node = &self.nodes[i];
        if node.path.is_empty() && Arc::strong_count(&node.lease) == 1 {
            self.nodes.remove(i);
        }
    }
    // Keep the inode and its position intact until a replacing rename commits.
    fn detach(&mut self, p: &str, dir: bool, uid: u32) -> Result<usize> {
        if !writable(p) {
            return Err(-30);
        }
        self.traverse(p, uid)?;
        self.nodes[self.lookup(parent(p))?].check(uid, 3)?;
        let i = self.lookup(p)?;
        if self.pinned(p) || (p == provider::DIRECTORY && self.nodes[i].uid == 0 && uid != 0) {
            return Err(-16);
        }
        // The shared scratch directory has sticky-directory semantics.
        if parent(p) == "/tmp" && uid != 0 && self.nodes[i].uid != uid {
            return Err(-1);
        }
        if self.nodes[i].dir() != dir {
            return Err(if dir { -20 } else { -21 });
        }
        if dir
            && self
                .nodes
                .iter()
                .any(|n| n.paths().any(|name| parent(name) == p))
        {
            return Err(-39);
        }
        // Last unlink releases the backing pages on the next commit. An
        // open description must still see the old bytes after slot reuse.
        if self.nodes[i].aliases.is_empty() && Arc::strong_count(&self.nodes[i].lease) > 1 {
            self.nodes[i].materialize()?;
        }
        let d = self.lookup(parent(p))?;
        self.nodes[d].changed(true);
        let node = &mut self.nodes[i];
        node.changed(false);
        if node.path == p {
            node.path = node.aliases.pop().unwrap_or_default();
        } else {
            node.aliases.retain(|a| a != p);
        }
        self.dirty |= home(p);
        Ok(i)
    }
    pub fn rename(&mut self, p: &str, to: &str, uid: u32) -> Result<()> {
        self.rename_at(p, to, uid, false)
    }
    // One filesystem lock covers identity validation and publication. Zero
    // means that the caller has not approved replacing any destination.
    pub fn rename_checked(
        &mut self, p: &str, to: &str, uid: u32, source: u64, replace: u64,
    ) -> Result<()> {
        if self.stat(p, uid)?.0 != source || (replace != 0 && self.stat(to, uid)?.0 != replace) {
            return Err(-116); // ESTALE
        }
        self.rename_at(p, to, uid, replace == 0)
    }

    pub fn rename_at(&mut self, p: &str, to: &str, uid: u32, no_replace: bool) -> Result<()> {
        if self.pinned(p) || self.pinned(to) {
            return Err(-16);
        }
        if !writable(p) || !writable(to) || home(p) != home(to) {
            return Err(-18);
        }
        self.traverse(p, uid)?;
        self.traverse(to, uid)?;
        let from_parent = self.lookup(parent(p))?;
        let to_parent = self.lookup(parent(to))?;
        self.nodes[from_parent].check(uid, 3)?;
        self.nodes[to_parent].check(uid, 3)?;
        let src = self.lookup(p)?;
        let node = &self.nodes[src];
        if (parent(p) == "/tmp" || p == provider::DIRECTORY) && uid != 0 && node.uid != uid {
            return Err(-1);
        }
        let dir = node.dir();
        let dst = self.lookup(to).ok();
        if no_replace && dst.is_some() {
            return Err(-17);
        }
        if dst == Some(src) {
            return self.sync();
        }
        let prefix = format!("{p}/");
        if to.starts_with(&prefix) {
            return Err(-22);
        }
        let mut count = 0;
        for name in self
            .nodes
            .iter()
            .flat_map(Node::paths)
            .filter(|s| s.starts_with(&prefix))
        {
            if name.len() + to.len() - p.len() >= 256 {
                return Err(-36);
            }
            count += 1;
        }
        self.space(home(p), to.len().saturating_sub(p.len()) * (count + 1))?;
        // Only the target loses a name. Keep its link metadata, not a
        // clone of file data or page maps invalidated by a failed commit.
        let times = [src, from_parent, to_parent].map(|i| (i, self.nodes[i].times));
        let replaced = if let Some(i) = dst {
            let n = &self.nodes[i];
            let saved = (n.path.clone(), n.aliases.clone(), n.times);
            self.detach(to, dir, uid)?;
            Some(saved)
        } else {
            None
        };
        self.nodes[from_parent].changed(true);
        self.nodes[to_parent].changed(true);
        self.nodes[src].changed(false);
        self.move_paths(p, to);
        self.dirty |= home(p);
        if let Err(err) = self.sync() {
            // The destination was absent or empty. Every path under it
            // belongs to the move. Leave dirty set for the next sync, as
            // the header may have been written before a failed flush.
            self.move_paths(to, p);
            for (i, stamps) in times {
                self.nodes[i].times = stamps;
            }
            if let (Some(i), Some((path, aliases, stamps))) = (dst, replaced) {
                let n = &mut self.nodes[i];
                n.path = path;
                n.aliases = aliases;
                n.times = stamps;
            }
            return Err(err);
        }
        if let Some(i) = dst {
            self.reap(i);
        }
        Ok(())
    }
    fn move_paths(&mut self, from: &str, to: &str) {
        let prefix = format!("{from}/");
        for n in &mut self.nodes {
            for name in core::iter::once(&mut n.path).chain(n.aliases.iter_mut()) {
                if name == from || name.starts_with(&prefix) {
                    name.replace_range(..from.len(), to);
                }
            }
        }
    }
    fn limit(&self) -> usize {
        if self.sectors == 0 {
            RAM_LIMIT
        } else {
            (((self.sectors - 1) / 2 - 1).min(262144) as usize) * 512
        }
    }
    pub fn mount(&mut self, enable: bool) -> Result<()> {
        if self.pinned("/home") {
            return Err(-16);
        }
        if enable == self.mounted && !(enable && self.sectors == 0) {
            return Err(-16);
        }
        if enable {
            if self.sectors == 0
                && self.nodes.iter().any(|n| {
                    n.path.starts_with("/home/")
                        || (n.path == "/home" && Arc::strong_count(&n.lease) > 1)
                })
            {
                return Err(-16);
            }
            #[cfg(not(test))]
            let sectors = block::mount_capacity().ok_or(-19i64)?;
            #[cfg(test)]
            let sectors = self.sectors;
            if sectors == 0 {
                return Err(-19);
            }
            let fresh = Self::load(sectors).inspect_err(|_| {
                #[cfg(not(test))]
                block::release_usb();
            })?;
            self.sectors = sectors;
            self.dirty = false;
            self.nodes.retain(|n| !home(&n.path));
            for mut node in fresh.nodes.into_iter().filter(|n| home(&n.path)) {
                node.id = self.next;
                self.next += 1;
                self.nodes.push(node);
            }
            self.generation = fresh.generation;
            self.legacy_slot = fresh.legacy_slot;
        } else {
            if self
                .nodes
                .iter()
                .any(|n| home(&n.path) && Arc::strong_count(&n.lease) > 1)
            {
                return Err(-16);
            }
            if self.sectors == 0 {
                return Err(-19);
            }
            self.sync()?;
            #[cfg(not(test))]
            block::release_usb();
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
#[cfg(feature = "lab-https")]
pub fn clear_resolver() {
    let _ = with(|fs| {
        let i = fs.lookup("/etc/resolv.conf")?;
        fs.nodes[i].data.clear();
        Ok(())
    });
}

#[cfg(not(test))]
pub fn set_resolver(ip: [u8; 4]) {
    if ip == [0; 4] {
        return;
    }
    let _ = with(|fs| {
        let i = fs.insert("/etc/resolv.conf", FILE | 0o444, 0);
        fs.nodes[i].data = format!("nameserver {}\n", crate::net::format_ipv4(ip)).into_bytes();
        Ok(())
    });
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
    #[cfg(feature = "lab-https")]
    if crate::monid::reserved() {
        // The boot CPU already spent this slot before /tmp existed. A
        // root-owned marker prevents an ordinary process from removing it.
        tree.insert("/tmp/.monid-call-0", FILE | 0o600, 0);
    }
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
    for name in [b"sdk.bin" as &[u8], b"emacs.bin"] {
        if let Some(b) = crate::boot_asset(name) {
            if tree.sdk(b).is_err() {
                crate::serial_println!("[sdk] invalid archive")
            }
        }
    }
    if let Some(icons) = crate::boot_asset(b"se98.rgba") {
        tree.publish("/usr/share/se98.rgba", Some(icons), FILE | 0o444)
            .expect("Compact icon module");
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
    if let Some(zip) = crate::boot_asset(b"python311.zip") {
        if zip.starts_with(b"PK\x03\x04") {
            tree.publish("/lib/python311.zip", Some(zip), FILE | 0o444)
                .expect("validated Python standard-library archive");
            if let Some(os) = crate::boot_asset(b"python-os.py") {
                tree.publish("/lib/python3.11/os.py", Some(os), FILE | 0o444)
                    .expect("Python os.py landmark");
            }
            tree.publish(
                "/lib/python3.11/lib-dynload/README",
                Some(b"Static CPython has no extension modules.\n"),
                FILE | 0o444,
            )
            .expect("Python extension directory placeholder");
            crate::serial_println!("[vfs] Python stdlib mounted at /lib/python311.zip");
        } else {
            crate::serial_println!("[vfs] invalid Python standard-library archive");
        }
    }
    for &(path, bytes) in &[
        (
            "/etc/passwd",
            b"kui:x:1000:1000:kui:/home:/bin/ash\nguest:x:1001:1001:Guest:/tmp:/bin/ash\n"
                as &[u8],
        ),
        ("/etc/group", b"kui:x:1000:\nguest:x:1001:\n"),
        ("/etc/shells", b"/bin/ash\n/bin/sh\n"),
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
        pub static READ: Cell<usize> = const { Cell::new(0) };
        pub static WRITTEN: Cell<usize> = const { Cell::new(0) };
        static FAIL_AT: Cell<usize> = const { Cell::new(0) };
    }
    pub fn resize(sectors: usize) {
        IMAGE.with(|d| d.borrow_mut().resize(sectors * 512, 0));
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
        READ.set(READ.get() + b.len());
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
        WRITTEN.set(WRITTEN.get() + b.len());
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
        // Payload, data barrier, commit header, header barrier.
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
            assert_eq!(restored, old);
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
        let available = fs.limit() - RECORD - "/home/item".len();
        let size = available - (available / (PAGE + 8)) * 8;
        fs.truncate(&h, size).unwrap();
        assert_eq!(fs.mkdir("/home/full", 0o755, 1000), Err(-28));
        assert_eq!(fs.rename("/home/item", "/home/longer", 1000), Err(-28));
        fs.sync().unwrap();
        assert_eq!(
            Tree::load(4096)
                .unwrap()
                .stat("/home/item", 1000)
                .unwrap()
                .4,
            size
        );
    }
    #[test]
    fn usage_reports_namespace_capacity_and_shared_inode_pool() {
        let mut fs = Tree::new(0);
        let before = fs.usage("/tmp", 1000).unwrap();
        let h = fs.open("/tmp/item", 65, 0o600, 1000).unwrap();
        fs.write(&h, b"abc").unwrap();
        let after = fs.usage("/tmp", 1000).unwrap();
        assert_eq!(before.0, after.0);
        assert!(after.1 < before.1);
        assert_eq!(after.2, MAX_NODES as u64);
        assert!(after.3 < before.3);
        let home_usage = fs.usage("/home", 1000).unwrap();
        assert_eq!(home_usage.0, after.0);
        assert!(home_usage.1 > after.1);
        assert_eq!(home_usage.2, after.2);
        assert_eq!(home_usage.3, after.3);
        assert_eq!(fs.usage("/bin", 1000), Err(-19));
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

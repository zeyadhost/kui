//! Explicit data grants for all jobs, writable namespaces for local sessions. The mounted
//! data disk is cached for the boot, so descriptor operations never do PIO.
#[path = "pipe.rs"]
pub mod pipe;
#[path = "pty.rs"]
pub mod pty;
use crate::home;
use alloc::string::String;
use pipe::End;
extern crate alloc;
use alloc::{collections::VecDeque, string::ToString, sync::{Arc, Weak}, vec::Vec};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use spin::Mutex;
pub const DATA_ROOT: &str = "/data/";
pub const PATH_MAX: usize = 256;
pub const EBADF: i64 = -9;
pub const EFAULT: i64 = -14;
pub const EINVAL: i64 = -22;
const ENOENT: i64 = -2;
const EMFILE: i64 = -24;
const EROFS: i64 = -30;
const ESPIPE: i64 = -29;
pub const MAX_FDS: usize = 64;

pub struct TimerFd {
    pub clock: u8,
    pub nonblock: AtomicBool,
    pub state: Mutex<TimerFdState>,
}

pub struct TimerFdState {
    pub deadline: u64,
    pub interval: u64,
    pub unread: u64,
}

pub struct UnixListener {
    pub path: String,
    pub listening: bool,
    pub backlog: usize,
    pub nonblock: AtomicBool,
    pub pending: VecDeque<(End, End)>,
}

static UNIX_BINDINGS: Mutex<Vec<(String, Weak<Mutex<UnixListener>>)>> = Mutex::new(Vec::new());

pub const SOCK_TYPE: u32 = 0o140000;

// Same owner/group/other shift logic as home::Node::check, applied to the
// metadata tuple because socket nodes are never opened as file handles.
fn mode_allows(mode: u32, node_uid: u32, node_gid: u32, uid: u32, bits: u32) -> bool {
    let shift = if uid == node_uid {
        6
    } else if uid == node_gid {
        3
    } else {
        0
    };
    uid == 0 || (mode >> shift) & bits == bits
}

fn unix_binding(path: &str) -> Option<Arc<Mutex<UnixListener>>> {
    let mut bindings = UNIX_BINDINGS.lock();
    bindings.retain(|(_, weak)| weak.strong_count() != 0);
    bindings
        .iter()
        .find(|(name, _)| name == path)
        .and_then(|(_, weak)| weak.upgrade())
}

pub fn unix_unbind(path: &str) {
    UNIX_BINDINGS
        .lock()
        .retain(|(name, weak)| name != path || weak.strong_count() == 0);
}


#[derive(Clone, Copy)]
pub struct File {
    pub name: &'static str,
    pub bytes: &'static [u8],
}

#[derive(Clone)]
enum Descriptor {
    Stdin,
    Tty(u8),
    Ai,
    Local(home::Handle),
    Pipe(End),
    Pty(pty::Handle),
    Socket(End, End),
    UnixNew,
    UnixListener(Arc<Mutex<UnixListener>>),
    TimerFd(Arc<TimerFd>),
    #[cfg(target_os = "none")]
    Inet(crate::net::socket::Handle),
    Output(u8),
    Regular {
        file: File,
        status: Arc<AtomicU64>,
        offset: Arc<AtomicU64>,
    },
}

#[derive(Clone)]
pub struct Files {
    pub local: bool,
    pub browser: bool,
    pub gateway: bool,
    pub provider: Option<home::Provider>,
    pub uid: u32,
    pub cwd: String,
    pub mask: u32,
    cloexec: u64,
    pub(crate) grant: Option<File>,
    slots: alloc::boxed::Box<[Option<Descriptor>]>,
}

impl Files {
    pub fn regular(&self, fd: u64) -> Option<File> {
        match self.slots.get(fd as usize)?.as_ref()? {
            Descriptor::Regular { file, .. } => Some(*file),
            _ => None,
        }
    }
    pub fn redirect(&mut self, fd: usize, handle: home::Handle) {
        debug_assert!(fd <= 1 && self.stdio(fd as u64).is_some());
        self.slots[fd] = Some(Descriptor::Local(handle));
    }
    pub fn local_handle(&self, fd: u64) -> Option<home::Handle> {
        match self.slots.get(fd as usize)?.as_ref()? {
            Descriptor::Local(h) => Some(h.clone()),
            _ => None,
        }
    }
    pub fn valid(&self, fd: u64) -> bool {
        self.slots.get(fd as usize).is_some_and(Option::is_some)
    }
    pub fn flags(&self, fd: u64, pipes: &pipe::Pipes) -> Result<u64, i64> {
        let desc = self
            .slots
            .get(fd as usize)
            .and_then(Option::as_ref)
            .ok_or(EBADF)?;
        let nonblock = |enabled| if enabled { 0x800 } else { 0 };
        Ok(match desc {
            Descriptor::Stdin => 0,
            Descriptor::Tty(access) => u64::from(*access),
            Descriptor::Ai | Descriptor::Output(_) => 1,
            Descriptor::Regular { status, .. } => status.load(Relaxed),
            Descriptor::Local(h) => h.flags(),
            Descriptor::Pipe(end) => u64::from(end.writer) | nonblock(pipes.nonblock(*end)),
            Descriptor::Socket(r, _) => 2 | nonblock(pipes.nonblock(*r)),
            Descriptor::UnixNew => 2,
            Descriptor::UnixListener(h) => 2 | nonblock(h.lock().nonblock.load(Relaxed)),
            Descriptor::TimerFd(t) => nonblock(t.nonblock.load(Relaxed)),
            Descriptor::Pty(h) => 2 | nonblock(h.nonblock()),
            #[cfg(target_os = "none")]
            Descriptor::Inet(h) => 2 | nonblock(h.lock().nonblock),
        })
    }
    pub fn set_flags(&self, fd: u64, flags: u64, pipes: &mut pipe::Pipes) -> Result<i64, i64> {
        let desc = self
            .slots
            .get(fd as usize)
            .and_then(Option::as_ref)
            .ok_or(EBADF)?;
        let enabled = flags & 0x800 != 0;
        match desc {
            Descriptor::Local(h) => h.set_status(flags),
            Descriptor::Regular { status, .. } => {
                status.store((status.load(Relaxed) & !0xc00) | (flags & 0xc00), Relaxed)
            }
            Descriptor::Pipe(end) => pipes.set_nonblock(*end, enabled),
            Descriptor::Socket(r, w) => {
                pipes.set_nonblock(*r, enabled);
                pipes.set_nonblock(*w, enabled);
            }
            Descriptor::UnixListener(h) => h.lock().nonblock.store(enabled, Relaxed),
            Descriptor::TimerFd(t) => t.nonblock.store(enabled, Relaxed),
            Descriptor::UnixNew if enabled => return Err(EINVAL),
            Descriptor::Pty(h) => h.set_nonblock(enabled),
            #[cfg(target_os = "none")]
            Descriptor::Inet(h) => h.lock().nonblock = enabled,
            Descriptor::Stdin | Descriptor::Tty(_) | Descriptor::Output(_) if enabled => {
                return Err(EINVAL)
            }
            _ => (),
        }
        Ok(0)
    }
    pub fn available(&self, min: u64) -> Result<u64, i64> {
        if min >= MAX_FDS as u64 {
            return Err(EINVAL);
        }
        (min..MAX_FDS as u64)
            .find(|&fd| !self.valid(fd))
            .ok_or(EMFILE)
    }
    pub fn path(&self, dir: u64, name: &str) -> Result<String, i64> {
        self.walk(dir, name, true)
    }
    pub fn walk(&self, dir: u64, name: &str, follow: bool) -> Result<String, i64> {
        home::with(|fs| {
            if name.starts_with('/') || dir as i32 == -100 {
                return fs.walk(&self.cwd, name, self.uid, follow);
            }
            let h = self.local_handle(dir).ok_or(EBADF)?;
            if fs.metadata(&h)?.1 & 0o40000 == 0 {
                return Err(-20);
            }
            fs.walk(&fs.path(&h)?, name, self.uid, follow)
        })
    }
    pub fn open_path(&mut self, path: &str, flags: u64, mode: u32) -> Result<i64, i64> {
        if path == "/dev/ptmx"
            || (path.starts_with(DATA_ROOT)
                && !self.browser
                && !home::with(|fs| fs.stat(path, self.uid)).is_ok_and(|s| s.1 & 0o40000 != 0))
        {
            return self.open(path.as_bytes(), flags);
        }
        if !self.local {
            return Err(ENOENT);
        }
        self.available(0)?;
        let handle = home::with(|fs| fs.open(path, flags, mode & !self.mask, self.uid))?;
        self.allocate(Descriptor::Local(handle), flags)
    }
    pub fn open_ai(&mut self) -> Result<i64, i64> {
        self.allocate(Descriptor::Ai, 0x80000)
    }
    pub fn ai(&self, fd: u64) -> bool {
        self.gateway && matches!(self.slots.get(fd as usize), Some(Some(Descriptor::Ai)))
    }
    pub fn granted(&self) -> Option<File> {
        self.grant
    }
    pub fn new(grant: Option<File>) -> Self {
        let mut slots = alloc::vec![None; MAX_FDS].into_boxed_slice();
        slots[0] = Some(Descriptor::Stdin);
        slots[1] = Some(Descriptor::Output(1));
        slots[2] = Some(Descriptor::Output(2));
        Self {
            grant,
            local: false,
            browser: false,
            gateway: false,
            provider: None,
            uid: 1000,
            cwd: String::from("/"),
            mask: 0o022,
            slots,
            cloexec: 0,
        }
    }

    pub fn attach_pty(&mut self, handle: pty::Handle, flags: u64) -> Result<i64, i64> {
        self.allocate(Descriptor::Pty(handle), flags)
    }
    pub fn attach_tty(&mut self, flags: u64) -> Result<i64, i64> {
        // O_NOCTTY and O_LARGEFILE are no-ops here. allocate() preserves
        // O_CLOEXEC. Nonblocking terminal input is intentionally unsupported:
        // delivery is driven by blocked readers.
        if flags & !(3 | 0x100 | 0x8000 | 0x80000) != 0 {
            return Err(EINVAL);
        }
        self.allocate(Descriptor::Tty((flags & 3) as u8), flags)
    }
    pub fn control_tty(&self, fd: u64) -> Option<u8> {
        if let Descriptor::Tty(access) = self.slots.get(fd as usize)?.as_ref()? {
            Some(*access)
        } else {
            None
        }
    }
    fn allocate(&mut self, desc: Descriptor, flags: u64) -> Result<i64, i64> {
        let fd = self.slots.iter().position(Option::is_none).ok_or(EMFILE)?;
        self.slots[fd] = Some(desc);
        self.set_cloexec(fd, flags & 0x80000 != 0);
        Ok(fd as i64)
    }
    pub fn pty(&self, fd: u64) -> Option<pty::Handle> {
        if let Descriptor::Pty(h) = self.slots.get(fd as usize)?.as_ref()? {
            Some(h.clone())
        } else {
            None
        }
    }
    // PTYs are private to processes holding an endpoint. A guessed PTY
    // number alone must never grant access to another login.
    pub fn ptys(&self) -> impl Iterator<Item = &pty::Handle> {
        self.slots.iter().filter_map(|slot| match slot {
            Some(Descriptor::Pty(h)) if h.owner() == self.uid => Some(h),
            _ => None,
        })
    }
    pub fn pts(&self, path: &str) -> Option<&pty::Handle> {
        let number = path.strip_prefix("/dev/pts/")?.parse::<u32>().ok()?;
        self.ptys().find(|p| p.number() == number)
    }
    #[cfg(target_os = "none")]
    pub fn attach_inet(&mut self, h: crate::net::socket::Handle, flags: u64) -> Result<i64, i64> {
        self.allocate(Descriptor::Inet(h), flags)
    }
    #[cfg(target_os = "none")]
    pub fn inet(&self, fd: u64) -> Option<crate::net::socket::Handle> {
        if let Descriptor::Inet(h) = self.slots.get(fd as usize)?.as_ref()? {
            Some(h.clone())
        } else {
            None
        }
    }
    pub fn attach_unix(&mut self, flags: u64) -> Result<i64, i64> {
        self.allocate(Descriptor::UnixNew, flags)
    }

    pub fn unix_new(&self, fd: u64) -> bool {
        matches!(self.slots.get(fd as usize), Some(Some(Descriptor::UnixNew)))
    }

    pub fn unix_listener(&self, fd: u64) -> Option<Arc<Mutex<UnixListener>>> {
        if let Descriptor::UnixListener(h) = self.slots.get(fd as usize)?.as_ref()? {
            Some(h.clone())
        } else {
            None
        }
    }

    pub fn attach_timerfd(&mut self, clock: u8, flags: u64) -> Result<i64, i64> {
        let timer = Arc::new(TimerFd {
            clock,
            nonblock: AtomicBool::new(flags & 0x800 != 0),
            state: Mutex::new(TimerFdState {
                deadline: 0,
                interval: 0,
                unread: 0,
            }),
        });
        self.allocate(Descriptor::TimerFd(timer), flags)
    }

    pub fn timerfd(&self, fd: u64) -> Option<Arc<TimerFd>> {
        if let Descriptor::TimerFd(t) = self.slots.get(fd as usize)?.as_ref()? {
            Some(t.clone())
        } else {
            None
        }
    }

    pub fn unix_bind(&mut self, fd: u64, path: &str) -> Result<i64, i64> {
        if path.len() >= 108 || !path.starts_with('/') {
            return Err(EINVAL);
        }
        {
            let mut bindings = UNIX_BINDINGS.lock();
            bindings.retain(|(_, weak)| weak.strong_count() != 0);
            if bindings.iter().any(|(name, _)| name == path) {
                return Err(-98);
            }
            // Socket paths resolve through the guest filesystem like Linux:
            // creating the node enforces search permission on every parent
            // component and write permission on the containing directory.
            // kui listeners are kernel-tracked, so a node with no live
            // listener can never accept again; reclaim it like a retrying
            // daemon would instead of stranding the path forever.
            home::with(|fs| {
                if fs.create(path, SOCK_TYPE | (0o777 & !self.mask), self.uid).is_err() {
                    let _ = fs.remove(path, false, self.uid);
                    fs.create(path, SOCK_TYPE | (0o777 & !self.mask), self.uid)?;
                }
                Ok::<(), i64>(())
            })?;
            let listener = Arc::new(Mutex::new(UnixListener {
                path: path.to_string(),
                listening: false,
                backlog: 0,
                nonblock: AtomicBool::new(false),
                pending: VecDeque::new(),
            }));
            bindings.push((path.to_string(), Arc::downgrade(&listener)));
            match self.get(fd)? {
                Descriptor::UnixNew => {
                    *self.get(fd)? = Descriptor::UnixListener(listener);
                    Ok(0)
                }
                _ => Err(EINVAL),
            }
        }
    }

    pub fn unix_listen(&mut self, fd: u64, backlog: u64) -> Result<i64, i64> {
        let Some(listener) = self.unix_listener(fd) else {
            return Err(if self.valid(fd) { -95 } else { EBADF });
        };
        let mut listener = listener.lock();
        listener.listening = true;
        listener.backlog = (backlog as usize).clamp(1, 32);
        Ok(0)
    }

    pub fn unix_connect(
        &mut self,
        fd: u64,
        path: &str,
        pipes: &mut pipe::Pipes,
    ) -> Result<i64, i64> {
        if !matches!(self.get(fd)?, Descriptor::UnixNew) {
            return Err(-106);
        }
        // Connecting requires search permission on the path components
        // (enforced inside stat) and write permission on the socket node,
        // matching Linux. Permission failures propagate; anything else is
        // the same refusal a missing listener gives.
        match home::with(|fs| fs.stat(path, self.uid)) {
            Err(-13) => return Err(-13),
            Err(_) => return Err(-111),
            Ok(meta) => {
                if meta.1 & 0o170000 != SOCK_TYPE {
                    return Err(-111);
                }
                if !mode_allows(meta.1, meta.2, meta.3, self.uid, 2) {
                    return Err(-13);
                }
            }
        }
        let listener = unix_binding(path).ok_or(-111i64)?;
        let (server_read, client_write) = pipes.pair(false)?;
        let (client_read, server_write) = match pipes.pair(false) {
            Ok(pair) => pair,
            Err(error) => {
                pipes.close(server_read);
                pipes.close(client_write);
                return Err(error);
            }
        };
        {
            let mut listener = listener.lock();
            if !listener.listening {
                pipes.close(server_read);
                pipes.close(client_write);
                pipes.close(client_read);
                pipes.close(server_write);
                return Err(-111);
            }
            if listener.pending.len() >= listener.backlog {
                pipes.close(server_read);
                pipes.close(client_write);
                pipes.close(client_read);
                pipes.close(server_write);
                return Err(-11);
            }
            listener.pending.push_back((server_read, server_write));
        }
        *self.get(fd)? = Descriptor::Socket(client_read, client_write);
        Ok(0)
    }

    pub fn unix_accept(
        &mut self,
        fd: u64,
        flags: u64,
        pipes: &mut pipe::Pipes,
    ) -> Result<i64, i64> {
        let Some(listener) = self.unix_listener(fd) else {
            return Err(if self.valid(fd) { -95 } else { EBADF });
        };
        let Some((r, w)) = listener.lock().pending.pop_front() else {
            return Err(-11);
        };
        if flags & 0x800 != 0 {
            pipes.set_nonblock(r, true);
            pipes.set_nonblock(w, true);
        }
        self.allocate(Descriptor::Socket(r, w), flags)
    }

    pub fn stream_socket(&self, fd: u64) -> Option<(End, End)> {
        if let Descriptor::Socket(r, w) = self.slots.get(fd as usize)?.as_ref()? {
            Some((*r, *w))
        } else {
            None
        }
    }

    pub fn pipe_end(&self, fd: u64) -> Option<End> {
        match self.slots.get(fd as usize)? {
            Some(Descriptor::Pipe(end)) => Some(*end),
            _ => None,
        }
    }

    pub fn attach(&mut self, fd: usize, end: End) {
        debug_assert!(self.pipe_end(fd as u64).is_none());
        self.slots[fd] = Some(Descriptor::Pipe(end));
    }

    pub fn free_pair(&self) -> Result<[usize; 2], i64> {
        let mut free = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.is_none());
        Ok([free.next().ok_or(EMFILE)?.0, free.next().ok_or(EMFILE)?.0])
    }

    pub fn ends(&self) -> impl Iterator<Item = End> + '_ {
        (0..MAX_FDS).flat_map(|i| self.endpoints(i as u64).into_iter().flatten())
    }
    pub fn endpoints(&self, fd: u64) -> [Option<End>; 2] {
        match self.slots.get(fd as usize) {
            Some(Some(Descriptor::Socket(r, w))) => [Some(*r), Some(*w)],
            _ => [self.pipe_end(fd), None],
        }
    }
    pub fn io_end(&self, fd: u64, write: bool) -> Option<End> {
        let [r, w] = self.endpoints(fd);
        if write {
            w.or(r)
        } else {
            r
        }
    }
    pub fn poll(&self, fd: u64, events: i16, pipes: &pipe::Pipes) -> Result<i16, i64> {
        let desc = self
            .slots
            .get(fd as usize)
            .and_then(Option::as_ref)
            .ok_or(EBADF)?;
        Ok(match desc {
            // Unreachable through the syscall layer: inet's poll_fd decides
            // console-input readiness from the terminal binding and the
            // byte-stream EOF state before delegating.
            Descriptor::Stdin => 0,
            Descriptor::Ai | Descriptor::Output(_) => events & 4,
            Descriptor::Regular { .. } | Descriptor::Local(_) => events & 5,
            Descriptor::Pipe(end) => pipes.poll(*end, events),
            // Linux sockets, unlike pipes, report EOF as readable: the read
            // returns 0 at once. kui sockets are pipe pairs, so the EOF bit
            // is added here where the descriptor kind is known.
            Descriptor::Socket(r, w) => {
                let mut status = pipes.poll(*r, events & 1) | pipes.poll(*w, events & 4);
                if !pipes.writer_open(*r) {
                    status |= events & 1;
                }
                status
            }
            Descriptor::Pty(h) => h.poll(events),
            Descriptor::UnixListener(h) => {
                if h.lock().pending.is_empty() {
                    0
                } else {
                    events & 1
                }
            }
            Descriptor::UnixNew => 0,
            Descriptor::TimerFd(t) => {
                let state = t.state.lock();
                #[cfg(target_os = "none")]
                let expired = state.deadline != 0
                    && crate::arch::pic_pit::uptime_ms() >= state.deadline;
                #[cfg(not(target_os = "none"))]
                let expired = false;
                if state.unread != 0 || expired {
                    events & 1
                } else {
                    0
                }
            }
            // Terminal input arrives through blocked readers, so poll cannot
            // observe it. Output behaves like the other terminal streams.
            Descriptor::Tty(access) => {
                if *access == 0 {
                    0
                } else {
                    events & 4
                }
            }
            #[cfg(target_os = "none")]
            Descriptor::Inet(h) => h.lock().poll(events),
        })
    }
    pub fn socket(&mut self, fd: usize, r: End, w: End) {
        self.slots[fd] = Some(Descriptor::Socket(r, w));
    }
    pub fn set_cloexec(&mut self, fd: usize, on: bool) {
        if on {
            self.cloexec |= 1 << fd;
        } else {
            self.cloexec &= !(1 << fd);
        }
    }
    pub fn exec_mask(&self) -> u64 {
        self.cloexec
    }
    pub fn duplicate(&mut self, old: u64, new: Option<u64>, cloexec: bool) -> Result<usize, i64> {
        let src = self.get(old)?.clone();
        let index = match new {
            Some(n) if n < MAX_FDS as u64 => n as usize,
            Some(_) => return Err(EBADF),
            None => self.slots.iter().position(Option::is_none).ok_or(EMFILE)?,
        };
        if old != index as u64 {
            self.slots[index] = Some(src);
            self.set_cloexec(index, cloexec);
        }
        Ok(index)
    }

    pub fn open(&mut self, path: &[u8], flags: u64) -> Result<i64, i64> {
        if path == b"/dev/ptmx" {
            return self.attach_pty(pty::Handle::new(flags, self.uid), flags);
        }
        // Accept O_RDONLY, O_NONBLOCK, O_LARGEFILE and O_CLOEXEC.
        if flags & (3 | 0x40 | 0x200 | 0x400) != 0 {
            return Err(EROFS);
        }
        if flags & !(0x800 | 0x8000 | 0x80000) != 0 {
            return Err(EINVAL);
        }
        let file = self.grant.ok_or(ENOENT)?;
        if path.strip_prefix(DATA_ROOT.as_bytes()) != Some(file.name.as_bytes()) {
            return Err(ENOENT);
        }
        let fd = self.slots.iter().position(Option::is_none).ok_or(EMFILE)?;
        self.slots[fd] = Some(Descriptor::Regular {
            file,
            status: Arc::new(AtomicU64::new(flags & 0x8800)),
            offset: Arc::new(AtomicU64::new(0)),
        });
        self.set_cloexec(fd, flags & 0x80000 != 0);
        Ok(fd as i64)
    }

    fn get(&mut self, fd: u64) -> Result<&mut Descriptor, i64> {
        self.slots
            .get_mut(fd as usize)
            .and_then(Option::as_mut)
            .ok_or(EBADF)
    }

    pub fn close(&mut self, fd: u64) -> Result<i64, i64> {
        self.slots
            .get_mut(fd as usize)
            .and_then(Option::take)
            .ok_or(EBADF)?;
        self.set_cloexec(fd as usize, false);
        Ok(0)
    }

    pub fn stdio(&self, fd: u64) -> Option<u8> {
        match self.slots.get(fd as usize)?.as_ref()? {
            Descriptor::Stdin => Some(0),
            Descriptor::Output(stream) => Some(*stream),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn is_stdin(&self) -> bool {
        self.stdio(0) == Some(0)
    }

    pub fn can_write(&self, fd: u64) -> bool {
        matches!(self.stdio(fd), Some(1 | 2))
    }

    pub fn seek(&mut self, fd: u64, delta: i64, whence: u64) -> Result<i64, i64> {
        if let Some(h) = self.local_handle(fd) {
            let base = match whence {
                0 => 0,
                1 => h.offset.load(Relaxed) as i64,
                2 => home::with(|fs| Ok(fs.metadata(&h)?.4 as i64))?,
                _ => return Err(EINVAL),
            };
            let pos = base.checked_add(delta).filter(|&n| n >= 0).ok_or(EINVAL)?;
            h.offset.store(pos as u64, Relaxed);
            return Ok(pos);
        }
        let Descriptor::Regular { file, offset, .. } = self.get(fd)? else {
            return Err(ESPIPE);
        };
        let base = match whence {
            0 => 0,
            1 => offset.load(Relaxed) as i64,
            2 => file.bytes.len() as i64,
            _ => return Err(EINVAL),
        };
        let pos = base.checked_add(delta).filter(|&p| p >= 0).ok_or(EINVAL)?;
        offset.store(pos as u64, Relaxed);
        Ok(pos)
    }

    pub fn read(
        &mut self,
        fd: u64,
        count: u64,
        stdin: &mut &[u8],
        copy: impl FnOnce(&[u8]) -> bool,
    ) -> Result<i64, i64> {
        if let Some(h) = self.local_handle(fd) {
            return home::with(|fs| fs.read(&h, count as usize, copy));
        }
        let desc = self.get(fd)?;
        let bytes = match desc {
            Descriptor::Stdin => *stdin,
            Descriptor::Tty(0 | 2) => *stdin,
            Descriptor::Regular { file, offset, .. } => file
                .bytes
                .get(offset.load(Relaxed) as usize..)
                .unwrap_or_default(),
            _ => return Err(EBADF),
        };
        let len = bytes.len().min(count as usize);
        if len > 0 && !copy(&bytes[..len]) {
            return Err(EFAULT);
        }
        match desc {
            Descriptor::Stdin | Descriptor::Tty(_) => *stdin = &stdin[len..],
            Descriptor::Regular { offset, .. } => {
                offset.fetch_add(len as u64, Relaxed);
            }
            _ => unreachable!(),
        }
        Ok(len as i64)
    }
}

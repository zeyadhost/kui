//! Linux x86-64 file operations for directly launched local programs.
//! Other launchers retain their single read-only data grant.
use super::*;
use crate::home::{self, Result};
use core::sync::atomic::Ordering::Relaxed;
use vfs::{EBADF, EFAULT, EINVAL};

// A local file cannot sleep on another task. Process all its vectors under
// one scheduler lock, retaining a partial count on a later error.
pub(super) fn local_vectors(img: &UserImage, h: &home::Handle, f: &TrapFrame) -> Result<i64> {
    if f.rdx > 1024 {
        return Err(EINVAL);
    }
    let mut parts = Vec::new();
    let mut total = 0usize;
    for i in 0..f.rdx {
        let mut raw = [0; 16];
        if !img.copy_from_user(f.rsi.checked_add(i * 16).ok_or(EFAULT)?, &mut raw) {
            return Err(EFAULT);
        }
        let ptr = u64::from_le_bytes(raw[..8].try_into().unwrap());
        let len = usize::from_le_bytes(raw[8..].try_into().unwrap());
        total = total
            .checked_add(len)
            .filter(|&n| n <= isize::MAX as usize)
            .ok_or(EINVAL)?;
        if len > 0 {
            parts.push((ptr, len));
        }
    }
    home::with(|fs| {
        let mut done = 0;
        for (ptr, len) in parts {
            let count = len.min(65536 - done);
            let result = if f.rax == 19 {
                fs.read(h, count, |s| img.copy_to_user(ptr, s).is_some())
            } else {
                let mut data = alloc::vec![0;count];
                if !img.copy_from_user(ptr, &mut data) {
                    Err(EFAULT)
                } else {
                    fs.write(h, &data)
                }
            };
            match result {
                Err(e) if done == 0 => return Err(e),
                Err(_) => break,
                Ok(n) => {
                    done += n as usize;
                    if n as usize != len || done == 65536 {
                        break;
                    }
                }
            }
        }
        Ok(done as i64)
    })
}

pub(super) fn iovec(img: &UserImage, f: &mut TrapFrame) -> Result<bool> {
    if f.rdx > 1024 {
        return Err(EINVAL);
    }
    for i in 0..f.rdx {
        let mut raw = [0; 16];
        if !img.copy_from_user(f.rsi.checked_add(i * 16).ok_or(EFAULT)?, &mut raw) {
            return Err(EFAULT);
        }
        let n = u64::from_le_bytes(raw[8..].try_into().unwrap());
        if n > 0 {
            f.rsi = u64::from_le_bytes(raw[..8].try_into().unwrap());
            f.rdx = n;
            f.rax -= 19;
            return Ok(true);
        }
    }
    Ok(false)
}

fn string(img: &UserImage, ptr: u64) -> Result<String> {
    let mut buf = [0; vfs::PATH_MAX];
    for i in 0..vfs::PATH_MAX {
        if !img.copy_from_user(ptr.checked_add(i as u64).ok_or(EFAULT)?, &mut buf[i..=i]) {
            return Err(EFAULT);
        }
        if buf[i] == 0 {
            return core::str::from_utf8(&buf[..i])
                .map(String::from)
                .map_err(|_| EINVAL);
        }
    }
    Err(-36)
}
fn put(img: &UserImage, addr: u64, bytes: &[u8]) -> Result<i64> {
    img.copy_to_user(addr, bytes).ok_or(EFAULT)?;
    Ok(0)
}
fn sysinfo(img: &UserImage, addr: u64, procs: usize) -> Result<i64> {
    let mut b = [0; 108];
    let total_kb = allocator::total_ram_kb() as u64;
    let (heap_used_kb, _) = allocator::heap_stats_kb();
    let (frames_used, _) = pmm::stats();
    let frame_kb = (frames_used * pmm::PAGE_SIZE / 1024) as u64;
    let free_kb = total_kb.saturating_sub(heap_used_kb as u64 + frame_kb);
    for (i, x) in [
        (0, pic_pit::uptime_ms() / 1000),
        (32, total_kb * 1024),
        (40, free_kb * 1024),
    ] {
        b[i..i + 8].copy_from_slice(&x.to_le_bytes())
    }
    let procs = procs.min(u16::MAX as usize) as u16;
    b[80..82].copy_from_slice(&procs.to_le_bytes());
    b[104..108].copy_from_slice(&1u32.to_le_bytes());
    put(img, addr, &b)
}

fn statfs_report(
    img: &UserImage,
    addr: u64,
    namespace: u64,
    (limit, free, files, ffree): (u64, u64, u64, u64),
) -> Result<i64> {
    // The writable namespaces enforce byte-granular rather than block-granular limits.
    const FRAGMENT: u64 = 1;
    let mut words = [0u64; 15];
    words[0] = 0x4b554946;
    words[1] = 4096;
    words[2] = limit / FRAGMENT;
    words[3] = free / FRAGMENT;
    words[4] = words[3];
    words[5] = files;
    words[6] = ffree;
    words[7] = namespace;
    words[8] = 255;
    words[9] = FRAGMENT;
    let mut b = [0; 120];
    for (i, word) in words.iter().enumerate() {
        b[i * 8..i * 8 + 8].copy_from_slice(&word.to_le_bytes())
    }
    put(img, addr, &b)
}

fn stat(
    img: &UserImage,
    addr: u64,
    (ino, mode, uid, gid, size, times, links): home::Metadata,
) -> Result<i64> {
    let mut b = [0; 144];
    for (i, x) in [
        (0, 1u64),
        (8, ino),
        (16, links),
        (72, times[0] as u64),
        (88, times[1] as u64),
        (104, times[2] as u64),
        (48, size as u64),
        (56, 4096),
        (64, size.div_ceil(512) as u64),
    ] {
        b[i..i + 8].copy_from_slice(&x.to_le_bytes())
    }
    for (i, x) in [(24, mode), (28, uid), (32, gid)] {
        b[i..i + 4].copy_from_slice(&x.to_le_bytes())
    }
    put(img, addr, &b)
}
fn pts_stat(pty: &vfs::pty::Handle) -> home::Metadata {
    let owner = pty.owner();
    let ino = (1u64 << 63) | u64::from(pty.number());
    (ino, 0o20600, owner, owner, 0, [0; 3], 1)
}
fn path_stat(files: &Files, p: &str) -> Result<home::Metadata> {
    if let Some(pty) = files.pts(p) {
        return Ok(pts_stat(pty));
    }
    if let Some(file) = files
        .granted()
        .filter(|f| p.strip_prefix("/data/") == Some(f.name))
    {
        return Ok((43, 0o100444, 0, 0, file.bytes.len(), [0; 3], 1));
    }
    home::with(|fs| fs.stat(p, files.uid))
}
impl Scheduler {
    pub(super) fn filesystem(&mut self, f: &TrapFrame) -> Option<Result<i64>> {
        let procs = self
            .tasks
            .iter()
            .filter(|task| task.linux && task.state != TaskState::Exited)
            .count();
        let t = &mut self.tasks[self.current];
        let files = t.files.as_mut()?;
        let img = t.image.as_ref()?;
        let has_tty = t.tty.is_some();
        let (nr, a, b, c, d, e) = (f.rax, f.rdi, f.rsi, f.rdx, f.r10, f.r8);
        let uid = files.uid;
        if nr == 105 {
            // The trusted shell child may drop to the guest identity before
            // opening redirections. Never allow the reverse transition.
            return Some(if uid as u64 == a {
                Ok(0)
            } else if uid == 1000
                && (1001..=65534).contains(&a)
                && files.local
                && t.capture.is_some()
                && t.tty.as_ref().is_some_and(|tty| !tty.binding.shell)
                && t.process.parent != 0
            {
                files.uid = a as u32;
                Ok(0)
            } else {
                Err(-1)
            });
        }
        if nr == 16 && b == 0x5421 {
            // FIONBIO is how CPython sockets change blocking mode.
            if !files.valid(a) {
                return Some(Err(EBADF));
            }
            return Some((|| {
                let mut raw = [0; 4];
                if !img.copy_from_user(c, &mut raw) {
                    return Err(EFAULT);
                }
                let current = files.flags(a, &self.pipes)?;
                let nonblock = if i32::from_le_bytes(raw) != 0 { 0x800 } else { 0 };
                files.set_flags(a, (current & !0x800) | nonblock, &mut self.pipes)
            })());
        }
        if nr == 72 {
            if !files.valid(a) {
                return Some(Err(EBADF));
            }
            return Some(match b {
                0 | 1030 => match files.available(c) {
                    Ok(fd) => self.duplicate(a, Some(fd), b == 1030),
                    Err(err) => Err(err),
                },
                1 => Ok(((files.exec_mask() >> a) & 1) as i64),
                2 => {
                    files.set_cloexec(a as usize, c & 1 != 0);
                    Ok(0)
                }
                3 => files.flags(a, &self.pipes).map(|v| v as i64),
                4 => files.set_flags(a, c, &mut self.pipes),
                _ => Err(EINVAL),
            });
        }
        if matches!(nr, 32 | 33 | 292) {
            // dup, dup2, dup3: descriptor table copies, valid for every kind.
            return Some(if nr == 292 && (a == b || c & !0x80000 != 0) {
                Err(EINVAL)
            } else {
                self.duplicate(a, (nr != 32).then_some(b), nr == 292 && c != 0)
            });
        }
        if matches!(nr, 2 | 257 | 85) {
            let (dir, ptr, flags, mode) = match nr {
                2 => (-100i64 as u64, a, b, c),
                85 => (-100i64 as u64, a, 577, b),
                _ => (a, b, c, d),
            };
            return Some((|| {
                let name = string(img, ptr)?;
                if !files.local {
                    return files.open(name.as_bytes(), flags);
                }
                let path = files.walk(dir, &name, flags & 0x20000 == 0 && flags & 0xc0 != 0xc0)?;
                if path == "/dev/ai0" {
                    if !files.gateway || flags & 3 != 1 { return Err(-13); }
                    gateway::claim(t.pid)?;
                    return files.open_ai();
                }
                if path == "/dev/tty" {
                    // A login session gets its controlling PTY slave. A desktop
                    // terminal task gets the control descriptor for its window.
                    let slave = files
                        .ptys()
                        .find(|p| !p.is_master() && p.session() == Some(t.process.sid))
                        .map(|p| p.open_slave(flags))
                        .transpose()?;
                    if let Some(slave) = slave {
                        return files.attach_pty(slave, flags);
                    }
                    // A task that holds a login-session slave never falls back
                    // to desktop input, even after setsid drops the association.
                    if !has_tty || files.ptys().any(|p| !p.is_master()) {
                        return Err(-6);
                    }
                    return files.attach_tty(flags);
                }
                if let Some(pty) = files.pts(&path) {
                    return files.attach_pty(pty.open_slave(flags)?, flags);
                }
                files.open_path(&path, flags, mode as u32)
            })());
        }
        let h = files.local_handle(a);
        if !files.local && !(matches!(nr, 1 | 18 | 17 | 74 | 75) && h.is_some()) {
            return None;
        }

        let at = -100i64 as u64;
        let get = || h.as_ref().ok_or(EBADF);
        let result: Result<i64> = (|| {
            let path = |dir, addr| {
                files.walk(
                    dir,
                    &string(img, addr)?,
                    !matches!(nr, 82 | 83 | 84 | 87 | 89 | 258 | 263 | 264 | 267 | 316),
                )
            };
            match nr {
                1 | 18 if h.is_some() => {
                    let mut data = alloc::vec![0;(c as usize).min(16384)];
                    if !img.copy_from_user(b, &mut data) {
                        return Err(EFAULT);
                    }
                    let handle = get()?;
                    let pos = handle.offset.load(Relaxed);
                    if nr == 18 {
                        handle.offset.store(d, Relaxed)
                    }
                    let res = home::with(|fs| fs.write(handle, &data));
                    if nr == 18 {
                        handle.offset.store(pos, Relaxed)
                    }
                    res
                }
                17 => {
                    let h = get()?;
                    let old = h.offset.swap(d, Relaxed);
                    let res = home::with(|fs| {
                        fs.read(h, c as usize, |s| img.copy_to_user(b, s).is_some())
                    });
                    h.offset.store(old, Relaxed);
                    res
                }
                4 | 6 | 262 => {
                    let (dir, ptr, out) = if nr == 262 { (a, b, c) } else { (at, a, b) };
                    let name = string(img, ptr)?;
                    if name.is_empty() && nr == 262 && d & 4096 != 0 {
                        if let Some(p) = files.pty(a).filter(|p| !p.is_master()) {
                            return stat(img, out, pts_stat(&p));
                        }
                        return stat(img, out, home::with(|fs| fs.metadata(get()?))?);
                    }
                    stat(
                        img,
                        out,
                        path_stat(
                            files,
                            &files.walk(dir, &name, nr != 6 && !(nr == 262 && d & 256 != 0))?,
                        )?,
                    )
                }
                5 => {
                    if !files.valid(a) {
                        return Err(EBADF);
                    }
                    if let Some(h) = &h {
                        stat(img, b, home::with(|fs| fs.metadata(h))?)
                    } else if let Some(p) = files.pty(a).filter(|p| !p.is_master()) {
                        stat(img, b, pts_stat(&p))
                    } else if let Some(file) = files.regular(a) {
                        stat(img, b, (43, 0o100444, 0, 0, file.bytes.len(), [0; 3], 1))
                    } else {
                        stat(
                            img,
                            b,
                            (
                                a + 100,
                                if files.stdio(a).is_some() || files.control_tty(a).is_some() {
                                    0o20666
                                } else {
                                    0o10600
                                },
                                uid,
                                uid,
                                0,
                                [0; 3],
                                1,
                            ),
                        )
                    }
                }
                21 | 269 | 439 => {
                    let (p, mask) = if nr == 21 {
                        (path(at, a)?, b)
                    } else {
                        (path(a, b)?, c)
                    };
                    let (_, mode, owner, group, ..) = path_stat(files, &p)?;
                    let bits = mode
                        >> if uid == owner {
                            6
                        } else if uid == group {
                            3
                        } else {
                            0
                        };
                    if mask > 7 {
                        return Err(EINVAL);
                    }
                    if bits & mask as u32 == mask as u32 {
                        Ok(0)
                    } else {
                        Err(-13)
                    }
                }
                63 => {
                    let mut raw = [0u8; 390];
                    for (i, s) in ["kui", "localhost", "1.0", "kui", "x86_64", "local"]
                        .iter()
                        .enumerate()
                    {
                        raw[65 * i..65 * i + s.len()].copy_from_slice(s.as_bytes())
                    }
                    put(img, a, &raw)
                }
                99 => sysinfo(img, a, procs),
                137 => {
                    let p = path(at, a)?;
                    let usage = home::with(|fs| fs.usage(&p, uid))?;
                    statfs_report(img, b, if home::home(&p) { 1 } else { 2 }, usage)
                }
                138 => {
                    let (p, usage) = home::with(|fs| {
                        let p = fs.path(get()?)?;
                        Ok((p.clone(), fs.usage_open(&p)?))
                    })?;
                    statfs_report(img, b, if home::home(&p) { 1 } else { 2 }, usage)
                }
                74 | 75 => {
                    get()?;
                    home::with(|fs| fs.sync())?;
                    Ok(0)
                }
                76 | 77 => {
                    let name = if nr == 76 {
                        path(at, a)?
                    } else {
                        String::new()
                    };
                    home::with(|fs| {
                        if nr == 76 {
                            let file = fs.open(&name, 1, 0, uid)?;
                            fs.truncate(&file, b as usize)
                        } else {
                            fs.truncate(get()?, b as usize)
                        }
                    })?;
                    Ok(0)
                }
                79 => {
                    let mut cwd = files.cwd.as_bytes().to_vec();
                    cwd.push(0);
                    if cwd.len() > b as usize {
                        return Err(-34);
                    }
                    put(img, a, &cwd)?;
                    Ok(cwd.len() as i64)
                }
                80 | 81 => {
                    let p = if nr == 80 {
                        path(at, a)?
                    } else {
                        home::with(|fs| fs.path(get()?))?
                    };
                    home::with(|fs| fs.list(&p, uid))?;
                    files.cwd = p;
                    Ok(0)
                }
                // Files publishes only the source and destination the user saw.
                0x4b09 => {
                    let src = files.walk(at, &string(img, a)?, false)?;
                    let dst = files.walk(at, &string(img, b)?, false)?;
                    home::with(|fs| fs.rename_checked(&src, &dst, uid, c, d))?;
                    Ok(0)
                }
                82 | 264 | 316 => {
                    const RENAME_NOREPLACE: u64 = 1;
                    if nr == 316 && e & !RENAME_NOREPLACE != 0 {
                        return Err(EINVAL);
                    }
                    let (s, t) = if nr == 82 {
                        (path(at, a)?, path(at, b)?)
                    } else {
                        (path(a, b)?, path(c, d)?)
                    };
                    home::with(|fs| fs.rename_at(&s, &t, uid, nr == 316 && e == RENAME_NOREPLACE))?;
                    Ok(0)
                }
                83 | 258 => {
                    let (p, mode) = if nr == 83 {
                        (path(at, a)?, b)
                    } else {
                        (path(a, b)?, c)
                    };
                    home::with(|fs| {
                        fs.mkdir(&p, mode as u32 & !files.mask, uid)?;
                        fs.sync()
                    })?;
                    Ok(0)
                }
                84 | 87 | 263 => {
                    let (p, dir) = if nr == 263 {
                        (path(a, b)?, c & 512 != 0)
                    } else {
                        (path(at, a)?, nr == 84)
                    };
                    home::with(|fs| {
                        fs.remove(&p, dir, uid)?;
                        fs.sync()
                    })?;
                    Ok(0)
                }
                86 | 265 => {
                    if nr == 265 && e & !0x400 != 0 {
                        return Err(EINVAL);
                    }
                    let (from, to) = if nr == 86 {
                        (
                            files.walk(at, &string(img, a)?, false)?,
                            files.walk(at, &string(img, b)?, false)?,
                        )
                    } else {
                        (
                            files.walk(a, &string(img, b)?, e & 0x400 != 0)?,
                            files.walk(c, &string(img, d)?, false)?,
                        )
                    };
                    home::with(|fs| {
                        fs.link(&from, &to, uid)?;
                        fs.sync()
                    })?;
                    Ok(0)
                }
                88 | 266 => {
                    let target = string(img, a)?;
                    let to = if nr == 88 {
                        files.walk(at, &string(img, b)?, false)?
                    } else {
                        files.walk(b, &string(img, c)?, false)?
                    };
                    home::with(|fs| {
                        fs.symlink(&target, &to, uid)?;
                        fs.sync()
                    })?;
                    Ok(0)
                }
                89 | 267 => {
                    let (name, buf, len) = if nr == 89 {
                        (path(at, a)?, b, c)
                    } else {
                        (path(a, b)?, c, d)
                    };
                    if len == 0 {
                        return Err(EINVAL);
                    }
                    // musl ttyname_r reads this link, then checks both inodes.
                    if let Some(p) = name
                        .strip_prefix("/proc/self/fd/")
                        .and_then(|s| s.parse().ok())
                        .and_then(|fd| files.pty(fd))
                        .filter(|p| !p.is_master())
                    {
                        let target = alloc::format!("/dev/pts/{}", p.number());
                        let n = target.len().min(len as usize);
                        put(img, buf, &target.as_bytes()[..n])?;
                        return Ok(n as i64);
                    }
                    home::with(|fs| {
                        let target = fs.readlink(&name, uid)?;
                        let n = target.len().min(len as usize);
                        put(img, buf, &target[..n])?;
                        Ok(n as i64)
                    })
                }
                280 => {
                    if d & !0x100 != 0 {
                        return Err(EINVAL);
                    }
                    let p = if b == 0 {
                        home::with(|fs| fs.path(get()?))?
                    } else {
                        files.walk(a, &string(img, b)?, d & 256 == 0)?
                    };
                    let mut times = None;
                    if c != 0 {
                        let mut raw = [0; 32];
                        if !img.copy_from_user(c, &mut raw) {
                            return Err(EFAULT);
                        }
                        let mut values = [None; 2];
                        let mut both_now = true;
                        for (item, ts) in values.iter_mut().zip(raw.chunks_exact(16)) {
                            let ns = i64::from_le_bytes(ts[8..].try_into().unwrap());
                            both_now &= ns == 0x3fffffff;
                            *item = match ns {
                                0x3fffffff => Some(home::now()),
                                0x3ffffffe => None,
                                0..=999999999 => {
                                    Some(i64::from_le_bytes(ts[..8].try_into().unwrap()))
                                }
                                _ => return Err(EINVAL),
                            };
                        }
                        if values == [None; 2] {
                            return Ok(0);
                        }
                        if !both_now {
                            times = Some(values);
                        }
                    }
                    home::with(|fs| {
                        fs.utime(&p, uid, times)?;
                        fs.sync()
                    })?;
                    Ok(0)
                }
                92 | 93 | 94 | 260 => {
                    let (name, owner, group) = match nr {
                        93 => (home::with(|fs| fs.path(get()?))?, b, c),
                        94 => (files.walk(at, &string(img, a)?, false)?, b, c),
                        260 if e & !256 == 0 => (files.walk(a, &string(img, b)?, e == 0)?, c, d),
                        260 => return Err(EINVAL),
                        _ => (path(at, a)?, b, c),
                    };
                    home::with(|fs| {
                        fs.chown(&name, owner as u32, group as u32, uid)?;
                        fs.sync()
                    })?;
                    Ok(0)
                }
                90 | 91 | 268 => {
                    let (p, mode) = match nr {
                        91 => (home::with(|fs| fs.path(get()?))?, b),
                        90 => (path(at, a)?, b),
                        _ => (path(a, b)?, c),
                    };
                    // devpts permissions stay private even when a login
                    // service requests group or world write access.
                    if files.pts(&p).is_some() {
                        return Err(-30);
                    }
                    home::with(|fs| {
                        fs.chmod(&p, mode as u32, uid)?;
                        fs.sync()
                    })?;
                    Ok(0)
                }
                95 => {
                    let old = files.mask;
                    files.mask = (a as u32) & 0o777;
                    Ok(old as i64)
                }
                102 | 104 | 107 | 108 => Ok(uid as i64),
                115 if a == 0 => Ok(1),
                115 => {
                    put(img, b, &uid.to_le_bytes())?;
                    Ok(1)
                }
                // musl seteuid/setegid use setresuid/setresgid when opening
                // authorized_keys. All six IDs equal the task's single UID.
                // A 32-bit -1 leaves a field unchanged. No transitions here.
                117 | 119 => {
                    if [a, b, c].iter().all(|&id| id as u32 == u32::MAX || id as u32 == uid) {
                        Ok(0)
                    } else {
                        Err(-1)
                    }
                }
                96 | 201 | 228 if nr != 228 || matches!(a, 0 | 5) => {
                    let ms = super::realtime_ms();
                    let secs = ms / 1000;
                    let pair = [secs.to_le_bytes(), ((ms % 1000) * 1_000_000).to_le_bytes()];
                    if nr == 201 {
                        if a != 0 {
                            put(img, a, &pair[0])?;
                        }
                        Ok(secs as i64)
                    } else if nr == 96 {
                        if b != 0 {
                            put(img, b, &[0; 8])?;
                        }
                        if a != 0 {
                            put(img, a, pair.as_flattened())?;
                        }
                        Ok(0)
                    } else {
                        put(img, b, pair.as_flattened())
                    }
                }
                162 => {
                    home::with(|fs| fs.sync())?;
                    Ok(0)
                }
                217 => {
                    let h = get()?;
                    let mut list = home::with(|fs| fs.list(&fs.path(h)?, uid))?;
                    list.insert(0, (".".into(), 1, 4));
                    list.insert(1, ("..".into(), 2, 4));
                    let mut idx = h.offset.load(Relaxed) as usize;
                    let mut data = Vec::new();
                    for (name, id, kind) in list.iter().skip(idx) {
                        let size = (20 + name.len()).next_multiple_of(8);
                        if data.len() + size > c as usize {
                            if data.is_empty() {
                                return Err(EINVAL);
                            }
                            break;
                        }
                        idx += 1;
                        let off = data.len();
                        data.extend_from_slice(&id.to_le_bytes());
                        data.extend_from_slice(&(idx as u64).to_le_bytes());
                        data.extend_from_slice(&(size as u16).to_le_bytes());
                        data.push(*kind);
                        data.extend_from_slice(name.as_bytes());
                        data.resize(off + size, 0);
                    }
                    put(img, b, &data)?;
                    h.offset.store(idx as u64, Relaxed);
                    Ok(data.len() as i64)
                }
                _ => Err(-38),
            }
        })();
        if result == Err(-38) {
            None
        } else {
            Some(result)
        }
    }
}

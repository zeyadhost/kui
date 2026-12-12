//! A process sees only the immutable files granted at launch. The mounted
//! data disk is cached for the boot, so descriptor operations never do PIO.
#[path = "pipe.rs"]
pub mod pipe;
use pipe::End;
extern crate alloc;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
pub const DATA_ROOT: &str = "/data/";
pub const PATH_MAX: usize = 128;
pub const EBADF: i64 = -9;
pub const EFAULT: i64 = -14;
pub const EINVAL: i64 = -22;
const ENOENT: i64 = -2;
const EMFILE: i64 = -24;
const EROFS: i64 = -30;
const ESPIPE: i64 = -29;
const MAX_FDS: usize = 16;

#[derive(Clone, Copy)]
pub struct File {
    pub name: &'static str,
    pub bytes: &'static [u8],
}

#[derive(Clone)]
enum Descriptor {
    Stdin,
    Pipe(End),
    Socket(End, End),
    Output(u8),
    Regular { file: File, offset: Arc<AtomicU64> },
}

#[derive(Clone)]
pub struct Files {
    cloexec: u16,
    grant: Option<File>,
    slots: [Option<Descriptor>; MAX_FDS],
}

impl Files {
    pub fn granted(&self) -> Option<File> {
        self.grant
    }
    pub fn new(grant: Option<File>) -> Self {
        let mut slots = [const { None }; MAX_FDS];
        slots[0] = Some(Descriptor::Stdin);
        slots[1] = Some(Descriptor::Output(1));
        slots[2] = Some(Descriptor::Output(2));
        Self {
            grant,
            slots,
            cloexec: 0,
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
    pub fn exec_mask(&self) -> u16 {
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
        // Accept O_RDONLY, O_LARGEFILE and O_CLOEXEC.
        if flags & (3 | 0x40 | 0x200 | 0x400) != 0 {
            return Err(EROFS);
        }
        if flags & !(0x8000 | 0x80000) != 0 {
            return Err(EINVAL);
        }
        let file = self.grant.ok_or(ENOENT)?;
        if path.strip_prefix(DATA_ROOT.as_bytes()) != Some(file.name.as_bytes()) {
            return Err(ENOENT);
        }
        let fd = self.slots.iter().position(Option::is_none).ok_or(EMFILE)?;
        self.slots[fd] = Some(Descriptor::Regular {
            file,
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
        let Descriptor::Regular { file, offset } = self.get(fd)? else {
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
        let desc = self.get(fd)?;
        let bytes = match desc {
            Descriptor::Stdin => *stdin,
            Descriptor::Socket(..) | Descriptor::Pipe(_) | Descriptor::Output(_) => {
                return Err(EBADF)
            }
            Descriptor::Regular { file, offset } => file
                .bytes
                .get(offset.load(Relaxed) as usize..)
                .unwrap_or_default(),
        };
        let len = bytes.len().min(count as usize);
        if len > 0 && !copy(&bytes[..len]) {
            return Err(EFAULT);
        }
        match desc {
            Descriptor::Stdin => *stdin = &stdin[len..],
            Descriptor::Regular { offset, .. } => {
                offset.fetch_add(len as u64, Relaxed);
            }
            Descriptor::Socket(..) | Descriptor::Pipe(_) | Descriptor::Output(_) => unreachable!(),
        }
        Ok(len as i64)
    }
}

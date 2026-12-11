//! A process sees only the immutable files granted at launch. The mounted
//! data disk is cached for the boot, so descriptor operations never do PIO.
#[path = "pipe.rs"]
pub mod pipe;
use pipe::End;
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

#[derive(Clone, Copy)]
enum Descriptor {
    Stdin,
    Pipe(End),
    Output,
    Regular { file: File, offset: u64 },
}

pub struct Files {
    grant: Option<File>,
    slots: [Option<Descriptor>; MAX_FDS],
}

impl Files {
    pub fn new(grant: Option<File>) -> Self {
        let mut slots = [None; MAX_FDS];
        slots[0] = Some(Descriptor::Stdin);
        slots[1] = Some(Descriptor::Output);
        slots[2] = Some(Descriptor::Output);
        Self { grant, slots }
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
        (0..MAX_FDS).filter_map(|i| self.pipe_end(i as u64))
    }

    pub fn open(&mut self, path: &[u8], flags: u64) -> Result<i64, i64> {
        // Accept O_RDONLY, O_LARGEFILE and O_CLOEXEC. There is no exec yet.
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
        self.slots[fd] = Some(Descriptor::Regular { file, offset: 0 });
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
        Ok(0)
    }

    pub fn can_write(&self, fd: u64) -> bool {
        matches!(self.slots.get(fd as usize), Some(Some(Descriptor::Output)))
    }

    pub fn seek(&mut self, fd: u64, delta: i64, whence: u64) -> Result<i64, i64> {
        let Descriptor::Regular { file, offset } = self.get(fd)? else {
            return Err(ESPIPE);
        };
        let base = match whence {
            0 => 0,
            1 => *offset as i64,
            2 => file.bytes.len() as i64,
            _ => return Err(EINVAL),
        };
        let pos = base.checked_add(delta).filter(|&p| p >= 0).ok_or(EINVAL)?;
        *offset = pos as u64;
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
            Descriptor::Pipe(_) | Descriptor::Output => return Err(EBADF),
            Descriptor::Regular { file, offset } => {
                file.bytes.get(*offset as usize..).unwrap_or_default()
            }
        };
        let len = bytes.len().min(count as usize);
        if len > 0 && !copy(&bytes[..len]) {
            return Err(EFAULT);
        }
        match desc {
            Descriptor::Stdin => *stdin = &stdin[len..],
            Descriptor::Regular { offset, .. } => *offset += len as u64,
            Descriptor::Pipe(_) | Descriptor::Output => unreachable!(),
        }
        Ok(len as i64)
    }
}

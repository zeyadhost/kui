//! Anonymous byte streams. Each inherited or duplicated endpoint owns a reference. All access is serialized by the scheduler, including endpoint close.
use super::{EBADF, EFAULT};

pub const CAPACITY: usize = 4096;
pub const EAGAIN: i64 = -11;
pub const EPIPE: i64 = -32;
const LIMIT: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct End {
    pub id: usize,
    pub writer: bool,
}

struct Pipe {
    bytes: [u8; CAPACITY],
    start: usize,
    len: usize,
    nonblock: [bool; 2],
    records: bool,
    reader: usize,
    writer: usize,
}

impl Pipe {
    const EMPTY: Self = Self {
        bytes: [0; CAPACITY],
        start: 0,
        len: 0,
        nonblock: [false; 2],
        records: false,
        reader: 0,
        writer: 0,
    };
}

pub struct Pipes([Pipe; LIMIT]);

impl Pipes {
    pub const fn new() -> Self {
        Self([Pipe::EMPTY; LIMIT])
    }

    pub fn pair(&mut self, nonblock: bool) -> Result<(End, End), i64> {
        let (id, p) = self
            .0
            .iter_mut()
            .enumerate()
            .find(|(_, p)| p.reader == 0 && p.writer == 0)
            .ok_or(-23i64)?;
        p.reader = 1;
        p.writer = 1;
        p.nonblock = [nonblock; 2];
        p.records = false;
        p.start = 0;
        p.len = 0;
        let input = End { id, writer: false };
        Ok((
            input,
            End {
                writer: true,
                ..input
            },
        ))
    }

    // There is one open file description per direction. Duplicating or
    // inheriting an endpoint shares status flags, never FD_CLOEXEC.
    pub fn nonblock(&self, end: End) -> bool {
        self.0[end.id].nonblock[end.writer as usize]
    }
    pub fn set_nonblock(&mut self, end: End, enabled: bool) {
        self.0[end.id].nonblock[end.writer as usize] = enabled;
    }

    pub fn records(&mut self, end: End) {
        self.0[end.id].records = true;
    }

    // Linux POLLIN/POLLOUT/POLLERR/POLLHUP bits for one endpoint. An empty
    // pipe at EOF reports the hangup alone, unlike a socket; measured on
    // Linux: poll revents are POLLHUP with no POLLIN for a drained pipe.
    pub fn poll(&self, end: End, events: i16) -> i16 {
        let p = &self.0[end.id];
        let mut status = 0;
        if end.writer {
            if p.reader == 0 {
                status |= 8;
            } else if p.len < CAPACITY {
                status |= events & 4;
            }
        } else {
            if p.len != 0 {
                status |= events & 1;
            }
            if p.writer == 0 {
                status |= 16;
            }
        }
        status
    }
    // True while the write side of the endpoint's pair is still open. vfs
    // uses this to give sockets their distinct readable-at-EOF semantics.
    pub fn writer_open(&self, end: End) -> bool {
        self.0[end.id].writer != 0
    }

    pub fn retain(&mut self, end: End) {
        let p = &mut self.0[end.id];
        if end.writer {
            p.writer += 1
        } else {
            p.reader += 1
        }
    }

    pub fn close(&mut self, end: End) {
        let p = &mut self.0[end.id];
        if end.writer {
            p.writer -= 1;
        } else {
            p.reader -= 1;
        }
    }

    pub fn read(
        &mut self,
        end: End,
        count: usize,
        copy: impl FnOnce(&[u8]) -> bool,
    ) -> Result<i64, i64> {
        let p = &mut self.0[end.id];
        if end.writer || p.reader == 0 {
            return Err(EBADF);
        }
        if count == 0 {
            return Ok(0);
        }
        if p.len == 0 {
            return if p.writer != 0 { Err(EAGAIN) } else { Ok(0) };
        }
        if p.records {
            let start = p.start;
            let size = u16::from_le_bytes([p.bytes[start], p.bytes[start + 1]]) as usize;
            let n = size.min(count);
            if n != 0 && !copy(&p.bytes[start + 2..start + 2 + n]) {
                return Err(EFAULT);
            }
            p.start += size + 2;
            p.len -= size + 2;
            return Ok(n as i64);
        }
        let n = p.len.min(count);
        if !copy(&p.bytes[p.start..p.start + n]) {
            return Err(EFAULT);
        }
        p.start += n;
        p.len -= n;
        Ok(n as i64)
    }

    pub fn write(
        &mut self,
        end: End,
        count: usize,
        copy: impl FnOnce(&mut [u8]) -> bool,
    ) -> Result<i64, i64> {
        let p = &mut self.0[end.id];
        if !end.writer || p.writer == 0 {
            return Err(EBADF);
        }
        if count == 0 && !p.records {
            return Ok(0);
        }
        if p.reader == 0 {
            return Err(EPIPE);
        }
        let header = if p.records { 2 } else { 0 };
        if p.records && count > CAPACITY - 2 {
            return Err(-90);
        }
        let n = count.min((CAPACITY - p.len).saturating_sub(header));
        // Small writes are atomic. Larger writes can return a short count.
        if (p.records && CAPACITY - p.len < header)
            || (n == 0 && count != 0)
            || (count <= CAPACITY && n < count)
        {
            return Err(EAGAIN);
        }
        if p.start + p.len + n + header > CAPACITY {
            p.bytes.copy_within(p.start..p.start + p.len, 0);
            p.start = 0;
        }
        let pos = p.start + p.len;
        if header != 0 {
            p.bytes[pos..pos + 2].copy_from_slice(&(n as u16).to_le_bytes());
        }
        if n != 0 && !copy(&mut p.bytes[pos + header..pos + header + n]) {
            return Err(EFAULT);
        }
        p.len += n + header;
        Ok(n as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backpressure_atomicity_and_drain() {
        let mut pipes = Pipes::new();
        let (r, w) = pipes.pair(false).unwrap();
        assert_eq!(pipes.read(r, 1, |_| true), Err(EAGAIN));
        assert_eq!(
            pipes.write(w, CAPACITY + 1, |b| {
                b.fill(1);
                true
            }),
            Ok(CAPACITY as i64)
        );
        assert_eq!(pipes.read(r, 3, |_| true), Ok(3));
        assert_eq!(pipes.write(w, 4, |_| panic!()), Err(EAGAIN));
        assert_eq!(
            pipes.write(w, 3, |b| {
                b.fill(2);
                false
            }),
            Err(EFAULT)
        );
        assert_eq!(
            pipes.write(w, 3, |b| {
                b.fill(3);
                true
            }),
            Ok(3)
        );
        pipes.close(w);
        assert_eq!(pipes.read(r, CAPACITY, |_| false), Err(EFAULT));
        assert_eq!(
            pipes.read(r, CAPACITY, |b| b[..CAPACITY - 3].iter().all(|&x| x == 1)
                && b[CAPACITY - 3..] == [3; 3]),
            Ok(CAPACITY as i64)
        );
        assert_eq!(pipes.read(r, 1, |_| panic!()), Ok(0));
    }

    #[test]
    fn no_reuse_until_both_closed() {
        let mut pipes = Pipes::new();
        let (r, w) = pipes.pair(false).unwrap();
        pipes
            .write(w, 1, |b| {
                b[0] = 42;
                true
            })
            .unwrap();
        pipes.close(r);
        assert_eq!(pipes.write(w, 1, |_| panic!()), Err(EPIPE));
        for _ in 1..LIMIT {
            pipes.pair(true).unwrap();
        }
        assert!(pipes.pair(true).is_err());
        pipes.close(w);
        let (r, _) = pipes.pair(true).unwrap();
        assert_eq!(pipes.read(r, 1, |_| panic!()), Err(EAGAIN));
    }
}

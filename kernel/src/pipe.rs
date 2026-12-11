//! Anonymous byte streams. One reader and one writer per pipe until dup/fork
//! exist. All access is serialized by the scheduler, including endpoint close.
use super::{EBADF, EFAULT};

pub const CAPACITY: usize = 4096;
pub const EAGAIN: i64 = -11;
pub const EPIPE: i64 = -32;
const LIMIT: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct End {
    pub id: usize,
    pub writer: bool,
    pub nonblock: bool,
}

struct Pipe {
    bytes: [u8; CAPACITY],
    start: usize,
    len: usize,
    reader: bool,
    writer: bool,
}

impl Pipe {
    const EMPTY: Self = Self {
        bytes: [0; CAPACITY],
        start: 0,
        len: 0,
        reader: false,
        writer: false,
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
            .find(|(_, p)| !p.reader && !p.writer)
            .ok_or(-23i64)?;
        p.reader = true;
        p.writer = true;
        p.start = 0;
        p.len = 0;
        let input = End {
            id,
            writer: false,
            nonblock,
        };
        Ok((
            input,
            End {
                writer: true,
                ..input
            },
        ))
    }

    pub fn close(&mut self, end: End) {
        let p = &mut self.0[end.id];
        if end.writer {
            p.writer = false;
        } else {
            p.reader = false;
        }
    }

    pub fn read(
        &mut self,
        end: End,
        count: usize,
        copy: impl FnOnce(&[u8]) -> bool,
    ) -> Result<i64, i64> {
        let p = &mut self.0[end.id];
        if end.writer || !p.reader {
            return Err(EBADF);
        }
        if count == 0 {
            return Ok(0);
        }
        if p.len == 0 {
            return if p.writer { Err(EAGAIN) } else { Ok(0) };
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
        if !end.writer || !p.writer {
            return Err(EBADF);
        }
        if count == 0 {
            return Ok(0);
        }
        if !p.reader {
            return Err(EPIPE);
        }
        let n = count.min(CAPACITY - p.len);
        // Small writes are atomic. Larger writes can return a short count.
        if n == 0 || (count <= CAPACITY && n < count) {
            return Err(EAGAIN);
        }
        if p.start + p.len + n > CAPACITY {
            p.bytes.copy_within(p.start..p.start + p.len, 0);
            p.start = 0;
        }
        let pos = p.start + p.len;
        if !copy(&mut p.bytes[pos..pos + n]) {
            return Err(EFAULT);
        }
        p.len += n;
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

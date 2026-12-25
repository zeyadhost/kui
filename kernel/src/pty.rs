//! Unix98 PTY pairs. Both ends share a line discipline. A descriptor copy
//! holds the open endpoint alive, including across fork and dup2.
extern crate alloc;
use alloc::{collections::VecDeque, sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use spin::Mutex;

const CAP: usize = 4096;
const EAGAIN: i64 = -11;
const EIO: i64 = -5;
static NEXT: AtomicU32 = AtomicU32::new(0);

/// Linux x86-64 TCGETS/TCSETS layout (the kernel ABI has 19 control bytes).
#[derive(Clone, Copy)]
pub struct Termios(pub [u8; 36]);
impl Default for Termios {
    fn default() -> Self {
        let mut b = [0u8; 36];
        for (i, x) in [0x500u32, 5, 0xbf, 0x8a3b].iter().enumerate() {
            b[i * 4..i * 4 + 4].copy_from_slice(&x.to_le_bytes());
        }
        b[17..].copy_from_slice(&[
            3, 28, 127, 21, 4, 0, 1, 0, 17, 19, 26, 0, 18, 15, 23, 22, 0, 0, 0,
        ]);
        Self(b)
    }
}
impl Termios {
    pub fn canonical(self) -> bool {
        self.0[12] & 2 != 0
    }
    pub fn echo(self) -> bool {
        self.0[12] & 8 != 0
    }
    pub fn isig(self) -> bool {
        self.0[12] & 1 != 0
    }
    pub fn min(self) -> usize {
        self.0[23] as usize
    }
    pub fn timeout(self) -> u64 {
        u64::from(self.0[22]) * 100
    }
    pub fn input(self, b: u8) -> Option<u8> {
        match b {
            b'\r' if self.0[0] & 128 != 0 => None,
            b'\r' if self.0[1] & 1 != 0 => Some(b'\n'),
            b'\n' if self.0[0] & 64 != 0 => Some(b'\r'),
            _ => Some(b),
        }
    }
}
struct Pair {
    number: u32,
    owner: u32,
    session: Option<u32>,
    locked: bool,
    master_open: bool,
    slaves: usize,
    had_peer: bool,
    settings: Termios,
    size: [u16; 4],
    pgid: u32,
    input: VecDeque<u8>,
    output: VecDeque<u8>,
    pending: Vec<u8>,
    signal: Option<(u32, u32, u8)>,
    // Each cooked line has an independent boundary, including zero-byte EOF.
    lines: VecDeque<usize>,
}
struct End {
    pair: Arc<Mutex<Pair>>,
    master: bool,
    nonblock: AtomicBool,
}
impl Drop for End {
    fn drop(&mut self) {
        let mut p = self.pair.lock();
        if self.master {
            p.master_open = false;
        } else {
            p.slaves -= 1;
        }
    }
}
#[derive(Clone)]
pub struct Handle(Arc<End>);
impl Handle {
    pub fn new(flags: u64, owner: u32) -> Self {
        let pair = Pair {
            number: NEXT.fetch_add(1, Ordering::Relaxed),
            owner,
            session: None,
            locked: true,
            master_open: true,
            slaves: 0,
            had_peer: false,
            settings: Termios::default(),
            size: [24, 80, 0, 0],
            pgid: 0,
            input: VecDeque::new(),
            output: VecDeque::new(),
            pending: Vec::new(),
            signal: None,
            lines: VecDeque::new(),
        };
        Self(Arc::new(End {
            pair: Arc::new(Mutex::new(pair)),
            master: true,
            nonblock: AtomicBool::new(flags & 0x800 != 0),
        }))
    }
    pub fn is_master(&self) -> bool {
        self.0.master
    }
    pub fn nonblock(&self) -> bool {
        self.0.nonblock.load(Ordering::Relaxed)
    }
    pub fn set_nonblock(&self, value: bool) {
        self.0.nonblock.store(value, Ordering::Relaxed)
    }
    pub fn number(&self) -> u32 {
        self.0.pair.lock().number
    }
    pub fn owner(&self) -> u32 {
        self.0.pair.lock().owner
    }
    pub fn session(&self) -> Option<u32> {
        self.0.pair.lock().session
    }
    pub fn claim(&self, sid: u32, pgid: u32) -> Result<(), i64> {
        let mut p = self.0.pair.lock();
        if self.is_master() || p.session.is_some_and(|owner| owner != sid) {
            return Err(-1);
        }
        p.session = Some(sid);
        p.pgid = pgid;
        Ok(())
    }
    pub fn locked(&self) -> bool {
        self.0.pair.lock().locked
    }
    pub fn set_locked(&self, value: bool) {
        self.0.pair.lock().locked = value
    }
    pub fn open_slave(&self, flags: u64) -> Result<Self, i64> {
        let mut p = self.0.pair.lock();
        if !p.master_open || p.locked {
            return Err(EIO);
        }
        if flags & !(0x80000 | 0x800 | 0x100 | 0x8000 | 3) != 0 {
            return Err(-22);
        }
        p.slaves += 1;
        p.had_peer = true;
        Ok(Self(Arc::new(End {
            pair: self.0.pair.clone(),
            master: false,
            nonblock: AtomicBool::new(flags & 0x800 != 0),
        })))
    }
    pub fn size(&self) -> [u16; 4] {
        self.0.pair.lock().size
    }
    pub fn resize(&self, size: [u16; 4]) {
        self.0.pair.lock().size = size;
    }
    pub fn pgid(&self) -> u32 {
        self.0.pair.lock().pgid
    }
    pub fn set_pgid(&self, id: u32) {
        self.0.pair.lock().pgid = id;
    }
    pub fn settings(&self) -> Termios {
        self.0.pair.lock().settings
    }
    pub fn configure(&self, settings: Termios) {
        let mut p = self.0.pair.lock();
        if p.settings.canonical() != settings.canonical() {
            p.lines.clear();
            if settings.canonical() {
                let n = p.input.len();
                if n != 0 {
                    p.lines.push_back(n)
                }
            } else {
                let editing = core::mem::take(&mut p.pending);
                p.input.extend(editing);
            }
        }
        p.settings = settings;
    }
    pub fn flush(&self, mode: u64) -> Result<i64, i64> {
        if mode > 2 {
            return Err(-22);
        }
        let mut p = self.0.pair.lock();
        if mode != 1 {
            p.input.clear();
            p.lines.clear();
            p.pending.clear();
        }
        if mode != 0 {
            p.output.clear()
        }
        Ok(0)
    }
    pub fn available(&self) -> usize {
        let p = self.0.pair.lock();
        if self.is_master() {
            p.output.len()
        } else {
            p.input.len()
        }
    }
    // Linux poll readiness for this endpoint. Input/output bits follow the
    // requested mask; error and hangup bits are unconditional, as in Linux.
    // Linux reports the write bit even when the write would fail at once,
    // but never while the buffer cannot take more: kui writes are partial
    // rather than blocking, so writers rely on the bit for backpressure.
    pub fn poll(&self, events: i16) -> i16 {
        let p = self.0.pair.lock();
        let master_gone = !p.master_open;
        let slaves_gone = p.had_peer && p.slaves == 0;
        let readable = if self.is_master() {
            // Reads fail with EIO once every slave is gone; Linux reports
            // the hangup alone, so only queued output counts here.
            !p.output.is_empty()
        } else if master_gone {
            true
        } else if p.settings.canonical() {
            // Any cooked line boundary counts, including a zero-byte EOF
            // record, because the read consumes it without blocking.
            !p.lines.is_empty()
        } else {
            !p.input.is_empty()
        };
        let writable = if self.is_master() {
            // accept() turns input away when the line discipline is full,
            // and when there is no room to echo it: both directions of the
            // backpressure decide the bit, since a writer would EAGAIN.
            let echo_room = !p.settings.echo() || p.output.len() + 3 <= CAP;
            p.input.len() + p.pending.len() < CAP && echo_room
        } else {
            p.output.len() < CAP
        };
        (if readable { events & 1 } else { 0 })
            | (if writable { events & 4 } else { 0 })
            | (if master_gone && !self.is_master() { 8 | 16 } else { 0 })
            | (if slaves_gone && self.is_master() { 16 } else { 0 })
    }
    pub fn take_signal(&self) -> Option<(u32, u32, u8)> {
        self.0.pair.lock().signal.take()
    }

    pub fn read(
        &self,
        n: usize,
        timed_out: bool,
        copy: impl FnOnce(&[u8]) -> bool,
    ) -> Result<i64, i64> {
        if n == 0 {
            return Ok(0);
        }
        let mut p = self.0.pair.lock();
        let cooked = !self.is_master() && p.settings.canonical();
        let mut want = n;
        if self.is_master() {
            if p.output.is_empty() {
                return Err(if p.had_peer && p.slaves == 0 {
                    EIO
                } else {
                    EAGAIN
                });
            }
        } else if cooked {
            let Some(&len) = p.lines.front() else {
                return if p.master_open { Err(EAGAIN) } else { Ok(0) };
            };
            want = want.min(len);
        } else if p.master_open && !timed_out {
            let minimum = p.settings.min().min(n);
            if p.input.len() < minimum || p.input.is_empty() && p.settings.timeout() != 0 {
                if !self.nonblock() || p.input.is_empty() {
                    return Err(EAGAIN);
                }
            }
        }
        let stream = if self.is_master() {
            &mut p.output
        } else {
            &mut p.input
        };
        let size = stream.len().min(want);
        if size != 0 && !copy(&stream.make_contiguous()[..size]) {
            return Err(-14);
        }
        stream.drain(..size);
        if cooked {
            let left = p.lines.front_mut().unwrap();
            *left -= size;
            if *left == 0 {
                p.lines.pop_front();
            }
        }
        Ok(size as i64)
    }
    pub fn write(&self, bytes: &[u8]) -> Result<i64, i64> {
        let mut p = self.0.pair.lock();
        if bytes.is_empty() {
            return Ok(0);
        }
        if !p.master_open {
            return Err(EIO);
        }
        let mut count = 0;
        for &b in bytes {
            if self.is_master() {
                if !p.accept(b) {
                    break;
                }
            } else if !p.emit(b) {
                break;
            }
            count += 1;
        }
        if count == 0 {
            Err(EAGAIN)
        } else {
            Ok(count)
        }
    }
}
impl Pair {
    fn emit(&mut self, b: u8) -> bool {
        let cr = b == b'\n' && self.settings.0[4] & 5 == 5;
        if self.output.len() + 1 + usize::from(cr) > CAP {
            return false;
        }
        if cr {
            self.output.push_back(b'\r')
        }
        self.output.push_back(b);
        true
    }
    fn accept(&mut self, b: u8) -> bool {
        let term = self.settings;
        let Some(b) = term.input(b) else { return true };
        let echo = term.echo();
        if echo && self.output.len() + 3 > CAP {
            return false;
        }
        let cc = &term.0[17..];
        if term.isig() && b != 0 {
            let signal = if b == cc[0] {
                Some(2)
            } else if b == cc[1] {
                Some(3)
            } else if b == cc[10] {
                Some(20)
            } else {
                None
            };
            if let Some(number) = signal {
                self.pending.clear();
                self.input.clear();
                self.lines.clear();
                if echo {
                    self.emit(b'\n');
                }
                if let Some(sid) = self.session {
                    self.signal.get_or_insert((sid, self.pgid, number));
                }
                return true;
            }
        }
        if !term.canonical() {
            if self.input.len() >= CAP {
                return false;
            }
            self.input.push_back(b);
            if echo {
                self.emit(b);
            }
            return true;
        }
        if b != 0 && b == cc[2] {
            if self.pending.pop().is_some() && echo {
                self.output.extend(b"\x08 \x08")
            }
            return true;
        }
        if b != 0 && b == cc[3] {
            self.pending.clear();
            if echo {
                self.emit(b'\n');
            }
            return true;
        }
        let eof = b != 0 && b == cc[4];
        let commit = eof || b == b'\n' || b != 0 && b == cc[11];
        if self.lines.len() >= CAP
            || self.input.len() + self.pending.len() >= CAP - usize::from(!commit)
        {
            // A single canonical line reserves room for its terminating newline.
            return self.pending.len() == CAP - 1 && !commit;
        }
        if !eof {
            self.pending.push(b);
            if echo {
                self.emit(b);
            }
        }
        if commit {
            self.lines.push_back(self.pending.len());
            self.input.extend(self.pending.drain(..));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupts_target_only_the_controlling_session() {
        let master = Handle::new(0, 1000);
        master.set_locked(false);
        let slave = master.open_slave(2).unwrap();
        assert_eq!(master.claim(4, 4), Err(-1));
        slave.claim(4, 4).unwrap();
        assert_eq!(slave.claim(5, 5), Err(-1));
        slave.set_pgid(8);
        assert_eq!(master.write(b"unfinished\x03"), Ok(11));
        assert_eq!(master.take_signal(), Some((4, 8, 2)));
        assert_eq!(master.take_signal(), None);
        master.write(b"done\n").unwrap();
        assert_eq!(slave.read(16, false, |data| data == b"done\n"), Ok(5));
    }
    #[test]
    fn canonical_echo_eof_and_hangup() {
        let master = Handle::new(0, 1000);
        assert!(master.open_slave(2).is_err());
        master.set_locked(false);
        let slave = master.open_slave(2).unwrap();
        master.write(b"ab\x7fc").unwrap();
        assert_eq!(slave.read(4, false, |_| false), Err(EAGAIN));
        master.write(b"\rX\n\x04").unwrap();
        assert_eq!(
            master.read(80, false, |b| b == b"ab\x08 \x08c\r\nX\r\n"),
            Ok(11)
        );
        assert_eq!(slave.read(4, false, |_| false), Err(-14));
        assert_eq!(slave.read(4, false, |b| b == b"ac\n"), Ok(3));
        assert_eq!(slave.read(4, false, |b| b == b"X\n"), Ok(2));
        assert_eq!(slave.read(4, false, |_| false), Ok(0));
        let other = slave.clone();
        drop(slave);
        assert_eq!(master.read(1, false, |_| true), Err(EAGAIN));
        drop(other);
        assert_eq!(master.read(1, false, |_| true), Err(EIO));
    }
    #[test]
    fn raw_flow_control_and_partial_reads() {
        let m = Handle::new(0, 1000);
        m.set_locked(false);
        let s = m.open_slave(2).unwrap();
        let mut settings = Termios([0; 36]);
        settings.0[23] = 4;
        s.configure(settings);
        assert_eq!(m.write(&[0, 3, 4]), Ok(3));
        assert_eq!(s.read(8, false, |_| true), Err(EAGAIN));
        assert_eq!(s.read(8, true, |b| b == [0, 3, 4]), Ok(3));
        assert_eq!(m.write(&[42; CAP + 1]), Ok(CAP as i64));
        assert_eq!(m.write(b"1"), Err(EAGAIN));
        assert_eq!(s.read(1, false, |b| b == [42]), Ok(1));
        assert_eq!(m.write(&[0]), Ok(1));
        drop(m);
        assert_eq!(s.read(CAP, false, |b| b[CAP - 1] == 0), Ok(CAP as i64));
        assert_eq!(s.read(1, false, |_| true), Ok(0));
    }
    #[test]
    fn poll_readiness_matches_read_states() {
        let m = Handle::new(0, 1000);
        m.set_locked(false);
        let s = m.open_slave(2).unwrap();
        // No committed input anywhere yet: only the write bit.
        assert_eq!(s.poll(5), 4);
        assert_eq!(m.poll(5), 4);
        // Canonical editing is not readable until the line is committed.
        assert_eq!(m.write(b"x"), Ok(1));
        assert_eq!(s.poll(5), 4);
        assert_eq!(m.write(b"\n"), Ok(1));
        assert_eq!(s.poll(5), 5);
        assert_eq!(s.read(4, false, |_| true), Ok(2));
        assert_eq!(s.poll(5), 4);
        // A zero-byte canonical EOF record leaves no bytes in the queue, but
        // the read consumes the record at once, so the slave must be readable.
        assert_eq!(m.write(b"\x04"), Ok(1));
        assert_eq!(s.available(), 0);
        assert_eq!(s.poll(5), 5);
        assert_eq!(s.read(4, false, |_| true), Ok(0));
        assert_eq!(s.poll(5), 4);
        // Drain the echoed input before measuring slave output alone.
        assert_eq!(m.read(8, false, |b| b == b"x\r\n"), Ok(3));
        assert_eq!(m.poll(5), 4);
        // Slave output makes the master readable.
        assert_eq!(s.write(b"ok"), Ok(2));
        assert_eq!(m.poll(5), 5);
        assert_eq!(m.read(4, false, |_| true), Ok(2));
        assert_eq!(m.poll(5), 4);
        // Closing every slave hangs the master up without a readable bit.
        let other = s.clone();
        drop(s);
        assert_eq!(m.poll(5), 4);
        drop(other);
        assert_eq!(m.poll(5), 4 | 16);
        assert_eq!(m.poll(1), 16);
        // Closing the master reports input, error and hangup on the slave.
        let m = Handle::new(0, 1000);
        m.set_locked(false);
        let s = m.open_slave(2).unwrap();
        drop(m);
        assert_eq!(s.poll(5), 1 | 4 | 8 | 16);
        // Error and hangup bits ignore the requested mask, input does not.
        assert_eq!(s.poll(0), 8 | 16);
        assert_eq!(s.poll(4), 4 | 8 | 16);
    }
    #[test]
    fn poll_write_bit_yields_to_backpressure() {
        let m = Handle::new(0, 1000);
        m.set_locked(false);
        let s = m.open_slave(2).unwrap();
        // Fill the slave-to-master output byte by byte: the slave loses its
        // write bit at capacity while the master stays readable.
        while s.write(&[42]) == Ok(1) {}
        assert_eq!(s.write(&[42]), Err(EAGAIN));
        assert_eq!(s.poll(4), 0);
        assert_eq!(m.poll(1), 1);
        // Draining one byte reopens the write bit.
        assert_eq!(m.read(1, false, |_| true), Ok(1));
        assert_eq!(s.poll(4), 4);
        // The same applies to the master-to-slave direction on a fresh pair.
        let m = Handle::new(0, 1000);
        m.set_locked(false);
        let _s = m.open_slave(2).unwrap();
        while m.write(&[42]) == Ok(1) {}
        assert_eq!(m.write(&[42]), Err(EAGAIN));
        assert_eq!(m.poll(4), 0);
    }
}

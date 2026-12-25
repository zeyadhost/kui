//! Linux poll/select readiness for the descriptor types kui implements.
//! Poll waiters re-scan their saved syscall frame when any endpoint changes.
use super::*;

const POLLIN: i16 = 1;
const POLLOUT: i16 = 4;
const POLLERR: i16 = 8;
const POLLHUP: i16 = 16;
const POLLNVAL: i16 = 32;
const MAX_POLL_FDS: u64 = 1024;

impl Scheduler {
    fn poll_descriptor(&self, index: usize, fd: u64, events: i16) -> i16 {
        let task = &self.tasks[index];
        let Some(files) = task.files.as_ref() else {
            return POLLNVAL;
        };
        if !files.valid(fd) {
            return POLLNVAL;
        }
        if let Some(stream) = files.stdio(fd) {
            return match stream {
                0 if task.stdin.len() > task.stdin_offset => events & POLLIN,
                1 | 2 => events & POLLOUT,
                _ => 0,
            };
        }
        if let Some(pty) = files.pty(fd) {
            return pty.poll(events);
        }
        #[cfg(target_os = "none")]
        if let Some(inet) = files.inet(fd) {
            return inet.lock().poll(events);
        }
        if let Some(listener) = files.unix_listener(fd) {
            let pending = !listener.lock().pending.is_empty();
            return if pending { events & POLLIN } else { 0 };
        }
        if let Some(timer) = files.timerfd(fd) {
            let mut ready = events & POLLOUT;
            if process::timerfd_ready(&timer) {
                ready |= events & POLLIN;
            }
            return ready;
        }
        if files.local_handle(fd).is_some() || files.regular(fd).is_some() {
            return events & (POLLIN | POLLOUT);
        }
        let [read, write] = files.endpoints(fd);
        let mut ready = 0;
        if let Some(end) = read {
            ready |= self.pipes.poll(end, events);
        }
        if let Some(end) = write {
            ready |= self.pipes.poll(end, events);
        }
        ready & (events | POLLERR | POLLHUP)
    }

    /// Evaluate a poll frame and update every revents field. The frame may
    /// belong to this task or to a descheduled waiter; both cases use the
    /// task's own page tables through its UserImage.
    fn poll_scan(&mut self, index: usize, frame: &TrapFrame) -> Result<i64, i64> {
        if frame.rsi > MAX_POLL_FDS {
            return Err(vfs::EINVAL);
        }
        let task = &self.tasks[index];
        let image = task.image.as_ref().ok_or(vfs::EFAULT)?;
        let mut count = 0i64;
        for n in 0..frame.rsi {
            let at = frame
                .rdi
                .checked_add(n.checked_mul(8).ok_or(vfs::EFAULT)?)
                .ok_or(vfs::EFAULT)?;
            let mut raw = [0; 8];
            if !image.copy_from_user(at, &mut raw) {
                return Err(vfs::EFAULT);
            }
            let fd = i32::from_le_bytes(raw[..4].try_into().unwrap());
            let events = i16::from_le_bytes(raw[4..6].try_into().unwrap());
            let ready = if fd < 0 {
                0
            } else {
                self.poll_descriptor(index, fd as u64, events)
            };
            if ready != 0 {
                count += 1;
            }
            if image.copy_to_user(at + 6, &ready.to_le_bytes()).is_none() {
                return Err(vfs::EFAULT);
            }
        }
        Ok(count)
    }

    fn poll_timeout(frame: &TrapFrame) -> Option<u64> {
        let ms = frame.rdx as u32 as i32;
        if ms < 0 {
            return None;
        }
        Some(pic_pit::uptime_ms().saturating_add(ms as u64))
    }


    fn fdset_has(set: &[u8; 128], fd: usize) -> bool {
        set[fd / 8] & (1 << (fd % 8)) != 0
    }
    fn fdset_set(set: &mut [u8; 128], fd: usize) {
        set[fd / 8] |= 1 << (fd % 8);
    }
    fn read_fdset(image: &UserImage, addr: u64) -> Result<[u8; 128], i64> {
        let mut set = [0; 128];
        if addr != 0 && !image.copy_from_user(addr, &mut set) {
            return Err(vfs::EFAULT);
        }
        Ok(set)
    }
    fn write_fdset(image: &UserImage, addr: u64, set: &[u8; 128]) -> Result<(), i64> {
        if addr != 0 && image.copy_to_user(addr, set).is_none() {
            return Err(vfs::EFAULT);
        }
        Ok(())
    }

    /// select/pselect readiness. Exceptfds never become ready because kui has
    /// no out-of-band or exception channel; valid descriptors simply do not
    /// contribute to the result count through that set.
    fn select_scan(&mut self, index: usize, frame: &TrapFrame, commit: bool) -> Result<i64, i64> {
        if frame.rdi > 1024 {
            return Err(vfs::EINVAL);
        }
        let task = &self.tasks[index];
        let image = task.image.as_ref().ok_or(vfs::EFAULT)?;
        let read_in = Self::read_fdset(image, frame.rsi)?;
        let write_in = Self::read_fdset(image, frame.rdx)?;
        let except_in = Self::read_fdset(image, frame.r10)?;
        let mut read_out = [0; 128];
        let mut write_out = [0; 128];
        let mut except_out = [0; 128];
        let mut count = 0i64;
        for fd in 0..frame.rdi as usize {
            let want_read = Self::fdset_has(&read_in, fd);
            let want_write = Self::fdset_has(&write_in, fd);
            let want_except = Self::fdset_has(&except_in, fd);
            if !want_read && !want_write && !want_except {
                continue;
            }
            let mut events = 0;
            if want_read {
                events |= POLLIN;
            }
            if want_write {
                events |= POLLOUT;
            }
            let ready = self.poll_descriptor(index, fd as u64, events);
            if want_read && ready & (POLLIN | POLLERR | POLLHUP) != 0 {
                Self::fdset_set(&mut read_out, fd);
                count += 1;
            }
            if want_write && ready & (POLLOUT | POLLERR | POLLHUP) != 0 {
                Self::fdset_set(&mut write_out, fd);
                count += 1;
            }
            if want_except && ready & POLLNVAL != 0 {
                Self::fdset_set(&mut except_out, fd);
                count += 1;
            }
        }
        if commit {
            Self::write_fdset(image, frame.rsi, &read_out)?;
            Self::write_fdset(image, frame.rdx, &write_out)?;
            Self::write_fdset(image, frame.r10, &except_out)?;
        }
        Ok(count)
    }

    fn readiness_scan(&mut self, index: usize, frame: &TrapFrame, commit: bool) -> Result<i64, i64> {
        match frame.rax {
            7 | 271 => self.poll_scan(index, frame),
            23 | 270 => self.select_scan(index, frame, commit),
            _ => Err(vfs::EINVAL),
        }
    }

    fn timespec_deadline(image: &UserImage, addr: u64) -> Result<u64, i64> {
        if addr == 0 {
            return Ok(u64::MAX);
        }
        let mut raw = [0; 16];
        if !image.copy_from_user(addr, &mut raw) {
            return Err(vfs::EFAULT);
        }
        let sec = i64::from_le_bytes(raw[..8].try_into().unwrap());
        let nsec = i64::from_le_bytes(raw[8..].try_into().unwrap());
        if sec < 0 || !(0..1_000_000_000).contains(&nsec) {
            return Err(vfs::EINVAL);
        }
        let ms = (sec as u64)
            .saturating_mul(1000)
            .saturating_add((nsec as u64).div_ceil(1_000_000));
        Ok(pic_pit::uptime_ms().saturating_add(ms))
    }

    fn timeval_deadline(image: &UserImage, addr: u64) -> Result<u64, i64> {
        if addr == 0 {
            return Ok(u64::MAX);
        }
        let mut raw = [0; 16];
        if !image.copy_from_user(addr, &mut raw) {
            return Err(vfs::EFAULT);
        }
        let sec = i64::from_le_bytes(raw[..8].try_into().unwrap());
        let usec = i64::from_le_bytes(raw[8..].try_into().unwrap());
        if sec < 0 || !(0..1_000_000).contains(&usec) {
            return Err(vfs::EINVAL);
        }
        let ms = (sec as u64)
            .saturating_mul(1000)
            .saturating_add((usec as u64).div_ceil(1000));
        Ok(pic_pit::uptime_ms().saturating_add(ms))
    }

    fn select_deadline(&mut self, frame: &TrapFrame) -> Result<u64, i64> {
        let image = self.tasks[self.current].image.as_ref().ok_or(vfs::EFAULT)?;
        match frame.rax {
            7 => Ok(Self::poll_timeout(frame).unwrap_or(u64::MAX)),
            271 => Self::timespec_deadline(image, frame.rdx),
            23 => Self::timeval_deadline(image, frame.r8),
            270 => Self::timespec_deadline(image, frame.r8),
            _ => Err(vfs::EINVAL),
        }
    }

    pub(super) fn poll_call(&mut self, frame: &mut TrapFrame) -> u64 {
        let rsp = frame as *mut TrapFrame as u64;
        let current = self.current;
        let nr = frame.rax;
        let scan = self.readiness_scan(current, frame, false);
        let immediate_timeout = match nr {
            7 => (frame.rdx as u32 as i32) == 0,
            23 | 270 | 271 => frame.r8 != 0 && matches!(self.select_deadline(frame), Ok(until) if until <= pic_pit::uptime_ms()),
            _ => false,
        };
        match scan {
            Err(error) => set_error(frame, rsp, error),
            Ok(ready) if ready != 0 || immediate_timeout => {
                if matches!(nr, 23 | 270) {
                    let _ = self.readiness_scan(current, frame, true);
                }
                frame.rax = ready as u64;
                rsp
            }
            Ok(_) => match self.select_deadline(frame) {
                Err(error) => set_error(frame, rsp, error),
                Ok(until) => {
                    frame.rax = nr;
                    self.switch(rsp, TaskState::Poll(until))
                }
            },
        }
    }

    /// Re-scan poll waiters after pipe/socket/terminal state or the timeout
    /// clock changes. Spurious scans simply leave the task asleep.
    pub(super) fn wake_polls(&mut self) {
        let now = pic_pit::uptime_ms();
        for index in 0..self.tasks.len() {
            let TaskState::Poll(until) = self.tasks[index].state else {
                continue;
            };
            let frame = unsafe { &mut *(self.tasks[index].saved_rsp as *mut TrapFrame) };
            let result = self.readiness_scan(index, frame, false);
            match result {
                Ok(ready) if ready != 0 => {
                    if matches!(frame.rax, 23 | 270) {
                        let _ = self.readiness_scan(index, frame, true);
                    }
                    frame.rax = ready as u64;
                    self.tasks[index].state = TaskState::Ready;
                }
                Ok(_) if now >= until => {
                    if matches!(frame.rax, 23 | 270) {
                        let _ = self.readiness_scan(index, frame, true);
                    }
                    frame.rax = 0;
                    self.tasks[index].state = TaskState::Ready;
                }
                Ok(_) => {}
                Err(error) => {
                    frame.rax = error as u64;
                    self.tasks[index].state = TaskState::Ready;
                }
            }
        }
    }
}

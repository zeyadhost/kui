//! Linux AF_INET descriptors for terminal jobs. Waiting uses saved trap frames
//! and the same desktop network pump as the kernel clients.
use super::*;
use crate::net::socket::{self, Address, Handle};
use vfs::{EFAULT, EINVAL};
const NONBLOCK: u64 = 0x800;
const DONTWAIT: u64 = 0x40;
const AGAIN: i64 = -11;

fn open(files: &mut Files, f: &TrapFrame) -> Result<i64, i64> {
    if !files.local || files.granted().is_some() {
        return Err(-1);
    }
    if f.rdi == 1 {
        if f.rsi & !(NONBLOCK | 0x80000) != 1 || f.rdx != 0 {
            return Err(if f.rdx == 0 { EINVAL } else { -93 });
        }
        return files.attach_unix(f.rsi);
    }
    if f.rdi != 2 {
        return Err(-97);
    }
    let stream = match f.rsi & !(NONBLOCK | 0x80000) {
        1 => true,
        2 => false,
        _ => return Err(EINVAL),
    };
    if f.rdx != 0 && f.rdx != if stream { 6 } else { 17 } {
        return Err(-93);
    }
    files.attach_inet(socket::open(stream, f.rsi & NONBLOCK != 0)?, f.rsi)
}

fn unix_address(img: &UserImage, ptr: u64, len: u64) -> Result<String, i64> {
    if !(3..=110).contains(&len) {
        return Err(EINVAL);
    }
    let mut bytes = [0; 110];
    if !img.copy_from_user(ptr, &mut bytes[..len as usize]) {
        return Err(EFAULT);
    }
    if bytes[..2] != [1, 0] {
        return Err(-97);
    }
    // Linux clients try the abstract namespace first. kui sockets are
    // filesystem-scoped, so report no listener and let libxcb fall back to
    // /tmp/.X11-unix/XN exactly as it does on a host without an abstract X socket.
    if bytes[2] == 0 {
        return Err(-111);
    }
    let path = &bytes[2..len as usize];
    let end = path.iter().position(|&b| b == 0).unwrap_or(path.len());
    let path = core::str::from_utf8(&path[..end]).map_err(|_| EINVAL)?;
    if path.is_empty() {
        return Err(EINVAL);
    }
    Ok(String::from(path))
}

fn put_unix_addr(img: &UserImage, ptr: u64, len: u64, path: Option<&str>) -> Result<(), i64> {
    let mut bytes = [0u8; 110];
    bytes[0] = 1;
    let mut n = 2;
    if let Some(path) = path {
        let raw = path.as_bytes();
        bytes[2..2 + raw.len()].copy_from_slice(raw);
        n += raw.len() + 1;
    }
    put(img, ptr, len, &bytes[..n])?;
    img.copy_to_user(len, &(n as u32).to_le_bytes()).ok_or(EFAULT)?;
    Ok(())
}
fn address(img: &UserImage, ptr: u64, len: u64) -> Result<Address, i64> {
    if len < 16 {
        return Err(EINVAL);
    }
    let mut bytes = [0; 16];
    if !img.copy_from_user(ptr, &mut bytes) {
        return Err(EFAULT);
    }
    if bytes[..2] != [2, 0] {
        return Err(-97);
    }
    Ok(Address {
        ip: bytes[4..8].try_into().unwrap(),
        port: u16::from_be_bytes([bytes[2], bytes[3]]),
    })
}
fn put(img: &UserImage, ptr: u64, len: u64, data: &[u8]) -> Result<(), i64> {
    let mut size = [0; 4];
    if !img.copy_from_user(len, &mut size) {
        return Err(EFAULT);
    }
    let n = u32::from_le_bytes(size).min(data.len() as u32) as usize;
    img.copy_to_user(ptr, &data[..n]).ok_or(EFAULT)?;
    img.copy_to_user(len, &(n as u32).to_le_bytes())
        .ok_or(EFAULT)
}
fn put_addr(img: &UserImage, ptr: u64, len: u64, addr: Address) -> Result<(), i64> {
    let mut bytes = [0u8; 16];
    bytes[0] = 2;
    bytes[2..4].copy_from_slice(&addr.port.to_be_bytes());
    bytes[4..8].copy_from_slice(&addr.ip);
    put(img, ptr, len, &bytes)?;
    img.copy_to_user(len, &16u32.to_le_bytes()).ok_or(EFAULT)
}
fn task_terminal_stdin(task: &TaskSlot) -> Option<usize> {
    task.tty
        .as_ref()
        .filter(|tty| tty.binding.input)
        .map(|_| task.stdin.len() - task.stdin_offset)
}

// Terminal stdin is a blocking interactive input, while a background Linux
// program's finite stdin behaves like a byte stream that reaches EOF. Keep
// interactive input not-ready until bytes are queued and preserve EOF polling
// for non-terminal input, including descriptors duplicated away from fd zero.
fn poll_fd(
    files: &Files,
    fd: u64,
    events: i16,
    pipes: &Pipes,
    terminal_stdin: Option<usize>,
) -> Result<i16, i64> {
    if files.stdio(fd) == Some(0) {
        return Ok(if terminal_stdin == Some(0) { 0 } else { events & 1 });
    }
    files.poll(fd, events, pipes)
}

// Linux pollfd is eight bytes. Negative descriptors are ignored, as in
// musl's parallel DNS query loop. Sleep and recheck through the normal pump.
fn poll_fds(
    img: &UserImage,
    files: &Files,
    pipes: &Pipes,
    terminal_stdin: Option<usize>,
    f: &TrapFrame,
) -> Result<i64, i64> {

    if f.rsi > 256 {
        return Err(EINVAL);
    }
    let mut ready = 0;
    for i in 0..f.rsi {
        let p = f.rdi.checked_add(i * 8).ok_or(EFAULT)?;
        let mut b = [0; 8];
        if !img.copy_from_user(p, &mut b) {
            return Err(EFAULT);
        }
        let fd = i32::from_le_bytes(b[..4].try_into().unwrap());
        let events = i16::from_le_bytes([b[4], b[5]]);
        let status = if fd < 0 {
            0


        } else {
            poll_fd(files, fd as u64, events, pipes, terminal_stdin).unwrap_or(32)

        };
        img.copy_to_user(p + 6, &status.to_le_bytes())
            .ok_or(EFAULT)?;
        if status != 0 {
            ready += 1;
        }
    }
    Ok(ready)
}

type FdBits = [u8; 128];
fn fd_bits(img: &UserImage, ptr: u64, len: usize) -> Result<FdBits, i64> {
    let mut bits = [0; 128];
    if ptr != 0 && len != 0 && !img.copy_from_user(ptr, &mut bits[..len]) {
        return Err(EFAULT);
    }
    Ok(bits)
}
fn bit(bits: &FdBits, fd: u64) -> bool {
    bits[(fd / 8) as usize] & (1 << (fd % 8)) != 0
}
fn set_bit(bits: &mut FdBits, fd: u64) {
    bits[(fd / 8) as usize] |= 1 << (fd % 8);
}
fn select_timeout(img: &UserImage, f: &TrapFrame) -> Result<Option<u64>, i64> {
    if f.r8 == 0 {
        return Ok(None);
    }
    let mut b = [0; 16];
    if !img.copy_from_user(f.r8, &mut b) {
        return Err(EFAULT);
    }
    let secs = i64::from_le_bytes(b[..8].try_into().unwrap());
    let usecs = i64::from_le_bytes(b[8..].try_into().unwrap());
    if secs < 0 || !(0..1_000_000).contains(&usecs) {
        return Err(EINVAL);
    }
    Ok(Some(
        (secs as u64)
            .saturating_mul(1000)
            .saturating_add((usecs as u64).saturating_add(999) / 1000),
    ))
}
// x86-64 select bitmaps use the same little-endian bit order as Linux.
// Input sets are only overwritten when the syscall is about to return;
// a descheduled waiter can therefore re-read them unchanged.
fn select_fds(
    img: &UserImage,
    files: &Files,
    pipes: &Pipes,
    terminal_stdin: Option<usize>,
    f: &TrapFrame,
    expired: bool,
) -> Result<i64, i64> {
    if f.rdi > 1024 {
        return Err(EINVAL);
    }
    let len = f.rdi.div_ceil(64) as usize * 8;
    let read_in = fd_bits(img, f.rsi, len)?;
    let write_in = fd_bits(img, f.rdx, len)?;
    let error_in = fd_bits(img, f.r10, len)?;
    let mut read_out = [0; 128];
    let mut write_out = [0; 128];
    let mut error_out = [0; 128];
    let mut ready = 0;
    for fd in 0..f.rdi {
        let want_read = bit(&read_in, fd);
        let want_write = bit(&write_in, fd);
        let want_error = bit(&error_in, fd);
        if !want_read && !want_write && !want_error {
            continue;
        }
        let events = i16::from(want_read) | i16::from(want_write) << 2 | i16::from(want_error) << 1;
        let status = poll_fd(files, fd, events, pipes, terminal_stdin)?;
        let hangup = status & (8 | 16) != 0;
        if want_read && (status & 1 != 0 || hangup) {
            set_bit(&mut read_out, fd);
            ready += 1;
        }
        if want_write && (status & 4 != 0 || hangup) {
            set_bit(&mut write_out, fd);
            ready += 1;
        }
        if want_error && status & 2 != 0 {
            set_bit(&mut error_out, fd);
            ready += 1;
        }
    }
    if len > 0 && (ready != 0 || expired) {
        if f.rsi != 0 {
            img.copy_to_user(f.rsi, &read_out[..len]).ok_or(EFAULT)?;
        }
        if f.rdx != 0 {
            img.copy_to_user(f.rdx, &write_out[..len]).ok_or(EFAULT)?;
        }
        if f.r10 != 0 {
            img.copy_to_user(f.r10, &error_out[..len]).ok_or(EFAULT)?;
        }
    }
    Ok(ready)
}

fn transfer(
    img: &UserImage,
    files: &mut Files,
    h: &Handle,
    f: &TrapFrame,
    retry: bool,
) -> Result<i64, i64> {
    if f.rax == 49 {
        return socket::bind(h, address(img, f.rsi, f.rdx)?, files.uid);
    }
    if matches!(f.rax, 43 | 288) {
        let flags = if f.rax == 288 { f.r10 } else { 0 };
        if flags & !(NONBLOCK | 0x80000) != 0 {
            return Err(EINVAL);
        }
        files.available(0)?;
        let child = socket::accept(h, flags & NONBLOCK != 0, |peer| {
            if f.rsi == 0 {
                Ok(())
            } else {
                put_addr(img, f.rsi, f.rdx, peer)
            }
        })?;
        return files.attach_inet(child, flags);
    }
    let mut sock = h.lock();
    match f.rax {
        50 => sock.listen(f.rsi as i32),
        42 => sock.connect(address(img, f.rsi, f.rdx)?, retry),
        1 | 44 => {
            if f.rax == 44 && f.r10 & !(DONTWAIT | 0x4000) != 0 {
                return Err(-95);
            }
            let to = if f.rax == 44 && f.r8 != 0 {
                Some(address(img, f.r8, f.r9)?)
            } else {
                None
            };
            const MAX_SEND: usize = 1472;
            if !sock.is_stream() && f.rdx > MAX_SEND as u64 {
                return Err(-90);
            }
            let n = (f.rdx as usize).min(MAX_SEND);
            let mut data = alloc::vec![0u8; n];
            if n != 0 && !img.copy_from_user(f.rsi, &mut data) {
                return Err(EFAULT);
            }
            sock.write(to, &data)
        }
        0 | 45 => {
            if f.rax == 45 && f.r10 & !DONTWAIT != 0 {
                return Err(-95);
            }
            sock.read(f.rdx as usize, |from, data| {
                if f.rax == 45 && f.r8 != 0 {
                    put_addr(img, f.r8, f.r9, from)?
                }
                img.copy_to_user(f.rsi, data).ok_or(EFAULT)
            })
        }
        54 => {
            // setsockopt: kui sockets have no send buffers to tune, no Nagle
            // and no reuse-address state. Accepting and ignoring keeps POSIX
            // servers (Dropbear sets SO_REUSEADDR/TCP_NODELAY) portable
            // without weakening the bind-time collision checks.
            if !matches!((f.rsi, f.rdx), (1, 2) | (6, 1)) {
                return Err(-92);
            }
            if f.r8 < 4 {
                return Err(EINVAL);
            }
            if !img.copy_from_user(f.r10, &mut [0; 4]) {
                return Err(EFAULT);
            }
            Ok(0)
        }
        47 => {
            // One scatter element and an optional sockaddr_in.
            let mut msg = [0; 56];
            if !img.copy_from_user(f.rsi, &mut msg) {
                return Err(EFAULT);
            }
            let at = |i: usize| u64::from_le_bytes(msg[i..i + 8].try_into().unwrap());
            if at(24) != 1 || f.rdx & !DONTWAIT != 0 {
                return Err(-95);
            }
            let mut io = [0; 16];
            if !img.copy_from_user(at(16), &mut io) {
                return Err(EFAULT);
            }
            let dst = u64::from_le_bytes(io[..8].try_into().unwrap());
            let len = u64::from_le_bytes(io[8..].try_into().unwrap());
            sock.read(len as usize, |from, data| {
                if at(0) != 0 {
                    put_addr(img, at(0), f.rsi + 8, from)?;
                }
                img.copy_to_user(f.rsi + 40, &[0; 12]).ok_or(EFAULT)?;
                img.copy_to_user(dst, data).ok_or(EFAULT)
            })
        }
        48 if f.rsi == 1 => sock.shutdown(),
        51 | 52 => {
            let value = if f.rax == 52 {
                sock.peer.ok_or(-107i64)?
            } else {
                Address {
                    ip: crate::net::local_ip(),
                    port: sock.port,
                }
            };
            put_addr(img, f.rsi, f.rdx, value)?;
            Ok(0)
        }
        55 if f.rsi == 1 => {
            let v: i32 = match f.rdx {
                3 => {
                    if sock.is_stream() {
                        1
                    } else {
                        2
                    }
                }
                4 => sock.socket_error(),
                _ => return Err(-92),
            };
            put(img, f.r10, f.r8, &v.to_le_bytes())?;
            Ok(0)
        }
        _ => Err(-95),
    }
}
impl Scheduler {
    pub(super) fn inet_call(&mut self, f: &mut TrapFrame) -> Option<u64> {
        let rsp = f as *mut _ as u64;
        if f.rax == 7 {
            let result = {
                let task = &self.tasks[self.current];
                poll_fds(
                    task.image.as_ref()?,
                    task.files.as_ref()?,
                    &self.pipes,
                    task_terminal_stdin(task),
                    f,
                )
            };

            let timeout = f.rdx as i32;
            if result == Ok(0) && timeout != 0 {
                let until = if timeout < 0 {
                    u64::MAX
                } else {
                    pic_pit::uptime_ms() + timeout as u64
                };
                return Some(self.switch(rsp, TaskState::Inet(until)));
            }
            f.rax = abi(result);
            return Some(rsp);
        }
        if f.rax == 23 {
            let task = &self.tasks[self.current];
            let img = task.image.as_ref()?;
            let timeout = match select_timeout(img, f) {
                Ok(value) => value,
                Err(error) => return Some(set_error(f, rsp, error)),
            };
            let result = select_fds(
                img,
                task.files.as_ref()?,
                &self.pipes,
                task_terminal_stdin(task),
                f,
                timeout == Some(0),
            );
            if result == Ok(0) && timeout != Some(0) {
                let until = timeout.map_or(u64::MAX, |ms| pic_pit::uptime_ms().saturating_add(ms));
                return Some(self.switch(rsp, TaskState::Inet(until)));
            }
            f.rax = abi(result);
            return Some(rsp);
        }
        let task = &mut self.tasks[self.current];
        if f.rax == 41 {
            f.rax = abi(open(task.files.as_mut()?, f));
            return Some(rsp);
        }
        if matches!(f.rax, 44 | 45) {
            let end = task
                .files
                .as_ref()
                .map(|files| files.endpoints(f.rdi))
                .and_then(|[read, write]| {
                    if read.is_some() && write.is_some() {
                        if f.rax == 44 { write } else { read }
                    } else {
                        None
                    }
                });
            if let Some(end) = end {
                // Pipe-backed socketpair ends transfer over the pipe pair.
                // MSG_NOSIGNAL is a no-op: kui reports EPIPE without ever
                // raising SIGPIPE, so the bit cannot change behavior.
                if f.r10 & !(DONTWAIT | 0x4000) != 0 || f.r8 != 0 || f.r9 != 0 {
                    return Some(set_error(f, rsp, -95));
                }
                return Some(self.pipe_io(f, end));
            }
        }
        if !matches!(f.rax, 0 | 1 | 42..=52 | 54 | 55 | 288) {
            return None;
        }
        let is_unix = task.files.as_ref().is_some_and(|files| {
            files.unix_new(f.rdi)
                || files.unix_listener(f.rdi).is_some()
                || files.stream_socket(f.rdi).is_some()
        });
        if is_unix {
            let result = match f.rax {
                0 | 1 | 44 | 45 => {
                    let Some((r, w)) = task.files.as_ref().and_then(|files| files.stream_socket(f.rdi)) else {
                        return {
                            f.rax = (-9i64) as u64;
                            Some(rsp)
                        };
                    };
                    let write = matches!(f.rax, 1 | 44);
                    f.rax = if write { 1 } else { 0 };
                    return Some(self.pipe_io(f, if write { w } else { r }));
                }
                49 => {
                    let path = unix_address(task.image.as_ref()?, f.rsi, f.rdx);
                    path.and_then(|path| match task.files.as_mut() {
                        Some(files) => files.unix_bind(f.rdi, &path),
                        None => Err(-9),
                    })
                }
                50 => task.files.as_mut()?.unix_listen(f.rdi, f.rsi),
                42 => {
                    let path = unix_address(task.image.as_ref()?, f.rsi, f.rdx);
                    match path {
                        Ok(path) => task
                            .files
                            .as_mut()?
                            .unix_connect(f.rdi, &path, &mut self.pipes),
                        Err(error) => Err(error),
                    }
                }
                43 | 288 => {
                    let flags = if f.rax == 288 { f.r10 } else { 0 };
                    if flags & !(NONBLOCK | 0x80000) != 0 {
                        Err(EINVAL)
                    } else {
                        task.files.as_mut()?.unix_accept(f.rdi, flags, &mut self.pipes)
                    }
                }
                47 => {
                    let mut msg = [0; 56];
                    if !task.image.as_ref()?.copy_from_user(f.rsi, &mut msg) {
                        Err(EFAULT)
                    } else {
                        let at = |i: usize| u64::from_le_bytes(msg[i..i + 8].try_into().unwrap());
                        if at(24) != 1 || f.rdx & !DONTWAIT != 0 {
                            Err(-95)
                        } else {
                            let mut io = [0; 16];
                            if !task.image.as_ref()?.copy_from_user(at(16), &mut io) {
                                Err(EFAULT)
                            } else {
                                let msghdr = f.rsi;
                                let Some((r, _w)) = task.files.as_ref().and_then(|files| files.stream_socket(f.rdi)) else {
                                    return {
                                        f.rax = (-9i64) as u64;
                                        Some(rsp)
                                    };
                                };
                                // No ancillary data exists on kui Unix sockets. Clear the
                                // kernel-owned output fields before the transfer; unlike the
                                // input buffer, these must change even when zero bytes are read.
                                if task.image.as_ref()?.copy_to_user(msghdr + 40, &0u64.to_le_bytes()).is_none()
                                    || task.image.as_ref()?.copy_to_user(msghdr + 48, &0u32.to_le_bytes()).is_none()
                                {
                                    Err(EFAULT)
                                } else {
                                f.rsi = u64::from_le_bytes(io[..8].try_into().unwrap());
                                f.rdx = u64::from_le_bytes(io[8..].try_into().unwrap());
                                f.rax = 0;
                                return Some(self.pipe_io(f, r));
                                }
                            }
                        }
                    }
                }
                48 => Ok(0),
                51 | 52 => {
                    let listener = task.files.as_ref()?.unix_listener(f.rdi);
                    let path = listener.as_ref().map(|h| h.lock().path.clone());
                    put_unix_addr(task.image.as_ref()?, f.rsi, f.rdx, path.as_deref()).map(|_| 0)
                }
                55 => {
                    let value: i32 = match f.rdx {
                        3 => 1,
                        4 => 0,
                        _ => return {
                            f.rax = (-92i64) as u64;
                            Some(rsp)
                        },
                    };
                    put(task.image.as_ref()?, f.r10, f.r8, &value.to_le_bytes()).map(|_| 0)
                }
                _ => Err(-95),
            };
            f.rax = abi(result);
            return Some(rsp);
        }
        let h = task.files.as_ref()?.inet(f.rdi)?;
        let result = transfer(task.image.as_ref()?, task.files.as_mut()?, &h, f, false);
        if result == Err(AGAIN)
            && !h.lock().nonblock
            && !(f.rax == 47 && f.rdx & DONTWAIT != 0)
            && !(matches!(f.rax, 44 | 45) && f.r10 & DONTWAIT != 0)
        {
            return Some(self.switch(rsp, TaskState::Inet(pic_pit::uptime_ms() + 4000)));
        }
        f.rax = abi(result);
        Some(rsp)
    }
}
pub fn poll_inet() {
    gdt_idt::without_interrupts(|| {
        socket::service();
        let now = pic_pit::uptime_ms();
        let mut sched = SCHED.lock();
        let sched = &mut *sched;

        for task in &mut sched.tasks {
            let TaskState::Inet(deadline) = task.state else {
                continue;
            };
            let f = unsafe { &mut *(task.saved_rsp as *mut TrapFrame) };
            if matches!(f.rax, 7 | 23) {
                let img = task.image.as_ref().unwrap();
                let files = task.files.as_ref().unwrap();
                let terminal_stdin = task_terminal_stdin(task);
                let result = if f.rax == 7 {
                    poll_fds(img, files, &sched.pipes, terminal_stdin, f)
                } else {
                    select_fds(img, files, &sched.pipes, terminal_stdin, f, now >= deadline)
                };

                if result == Ok(0) && now < deadline {
                    continue;
                }
                f.rax = abi(result);
                task.state = TaskState::Ready;
                continue;
            }
            let result = if let (Some(img), Some(h)) = (
                task.image.as_ref(),
                task.files.as_ref().and_then(|files| files.inet(f.rdi)),
            ) {
                transfer(img, task.files.as_mut().unwrap(), &h, f, true)
            } else {
                Err(-9)
            };
            if result == Err(AGAIN) && now < deadline {
                continue;
            }
            f.rax = abi(if result == Err(AGAIN) && f.rax == 42 {
                Err(-110)
            } else {
                result
            });
            task.state = TaskState::Ready;
        }
    })
}

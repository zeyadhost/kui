//! Linux AF_INET descriptors for terminal jobs. Waiting uses saved trap frames
//! and the same desktop network pump as the kernel clients.
use super::*;
use crate::net::socket::{self, Address, Handle};
use vfs::{EFAULT, EINVAL};
const NONBLOCK: u64 = 0x800;
const DONTWAIT: u64 = 0x40;
const AGAIN: i64 = -11;

fn open(files: &mut Files, f: &TrapFrame) -> Result<i64, i64> {
    if f.rdi != 2 {
        return Err(-97);
    }
    if !files.local || files.granted().is_some() {
        return Err(-1);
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
// Linux pollfd is eight bytes. Negative descriptors are ignored, as in
// musl's parallel DNS query loop. Sleep via the normal network pump.
fn poll_fds(img: &UserImage, files: &Files, pipes: &Pipes, f: &TrapFrame) -> Result<i64, i64> {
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
            files.poll(fd as u64, events, pipes).unwrap_or(32)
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
fn fd_bits(img: &UserImage, ptr: u64) -> Result<FdBits, i64> {
    let mut bits = [0; 128];
    if ptr != 0 && !img.copy_from_user(ptr, &mut bits) {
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
    f: &TrapFrame,
    publish: bool,
) -> Result<i64, i64> {
    if f.rdi > 1024 {
        return Err(EINVAL);
    }
    let read_in = fd_bits(img, f.rsi)?;
    let write_in = fd_bits(img, f.rdx)?;
    let error_in = fd_bits(img, f.r10)?;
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
        let status = files.poll(fd, events, pipes)?;
        let hangup = status & (8 | 16) != 0;
        let mut found = false;
        if want_read && (status & 1 != 0 || hangup) {
            set_bit(&mut read_out, fd);
            found = true;
        }
        if want_write && (status & 4 != 0 || hangup) {
            set_bit(&mut write_out, fd);
            found = true;
        }
        if want_error && status & 2 != 0 {
            set_bit(&mut error_out, fd);
            found = true;
        }
        ready += i64::from(found);
    }
    if publish {
        if f.rsi != 0 {
            img.copy_to_user(f.rsi, &read_out).ok_or(EFAULT)?;
        }
        if f.rdx != 0 {
            img.copy_to_user(f.rdx, &write_out).ok_or(EFAULT)?;
        }
        if f.r10 != 0 {
            img.copy_to_user(f.r10, &error_out).ok_or(EFAULT)?;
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
        return socket::bind(h, address(img, f.rsi, f.rdx)?);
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
            let mut data = [0; 1472];
            if !sock.is_stream() && f.rdx > data.len() as u64 {
                return Err(-90);
            }
            let n = (f.rdx as usize).min(data.len());
            if n != 0 && !img.copy_from_user(f.rsi, &mut data[..n]) {
                return Err(EFAULT);
            }
            sock.write(to, &data[..n])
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
            if f.rsi != 1 && f.rsi != 6 {
                return Err(-92);
            }
            let mut buf = [0; 16];
            if f.r8 > buf.len() as u64 || !img.copy_from_user(f.r10, &mut buf[..f.r8 as usize]) {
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
                poll_fds(task.image.as_ref()?, task.files.as_ref()?, &self.pipes, f)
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
            let result = {
                let task = &self.tasks[self.current];
                select_fds(
                    task.image.as_ref()?,
                    task.files.as_ref()?,
                    &self.pipes,
                    f,
                    false,
                )
            };
            if result == Ok(0) {
                let timeout = {
                    let task = &self.tasks[self.current];
                    select_timeout(task.image.as_ref()?, f)
                };
                let timeout = match timeout {
                    Ok(value) => value,
                    Err(error) => {
                        f.rax = abi(Err(error));
                        return Some(rsp);
                    }
                };
                if timeout != Some(0) {
                    let until = timeout.map_or(u64::MAX, |ms| {
                        pic_pit::uptime_ms().saturating_add(ms)
                    });
                    return Some(self.switch(rsp, TaskState::Inet(until)));
                }
            }
            if result.is_ok() {
                let task = &self.tasks[self.current];
                let published = select_fds(
                    task.image.as_ref()?,
                    task.files.as_ref()?,
                    &self.pipes,
                    f,
                    true,
                );
                f.rax = abi(published);
            } else {
                f.rax = abi(result);
            }
            return Some(rsp);
        }
        let task = &mut self.tasks[self.current];
        if f.rax == 41 {
            f.rax = abi(open(task.files.as_mut()?, f));
            return Some(rsp);
        }
        if !matches!(f.rax, 0 | 1 | 42..=52 | 54 | 55 | 288) {
            return None;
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
            if f.rax == 7 {
                let result = poll_fds(
                    task.image.as_ref().unwrap(),
                    task.files.as_ref().unwrap(),
                    &sched.pipes,
                    f,
                );
                if result == Ok(0) && now < deadline {
                    continue;
                }
                f.rax = abi(result);
                task.state = TaskState::Ready;
                continue;
            }
            if f.rax == 23 {
                let result = select_fds(
                    task.image.as_ref().unwrap(),
                    task.files.as_ref().unwrap(),
                    &sched.pipes,
                    f,
                    false,
                );
                if result == Ok(0) && now < deadline {
                    continue;
                }
                let result = if result.is_ok() {
                    select_fds(
                        task.image.as_ref().unwrap(),
                        task.files.as_ref().unwrap(),
                        &sched.pipes,
                        f,
                        true,
                    )
                } else {
                    result
                };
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

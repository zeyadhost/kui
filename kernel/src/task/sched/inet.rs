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
fn descriptor_status(
    files: &Files,
    pipes: &Pipes,
    stdin_ready: bool,
    fd: i32,
    events: i16,
) -> Result<i16, i64> {
    let fd = fd as u64;
    if let Some(h) = files.inet(fd) {
        return Ok(h.lock().poll(events));
    }
    if files.local_handle(fd).is_some() || files.regular(fd).is_some() {
        return Ok(events & 5);
    }
    if files.endpoints(fd).iter().any(Option::is_some) {
        let mut status = 0;
        for end in files.endpoints(fd).into_iter().flatten() {
            status |= pipes.poll(end, events);
        }
        return Ok(status);
    }
    if let Some(h) = files.pty(fd) {
        return Ok(h.poll(events));
    }
    if files.stdio(fd) == Some(0) {
        return Ok(if stdin_ready { events & 1 } else { 0 });
    }
    if files.stdio(fd).is_some() {
        return Ok(events & 4);
    }
    if !files.valid(fd) {
        return Ok(32);
    }
    Err(-95)
}

// Linux pollfd is eight bytes. Negative descriptors are ignored, as in
// musl's parallel DNS query loop. Sleep via the normal network pump.
fn poll_fds(
    img: &UserImage,
    files: &Files,
    pipes: &Pipes,
    stdin_ready: bool,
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
            descriptor_status(files, pipes, stdin_ready, fd, events)?
        };
        img.copy_to_user(p + 6, &status.to_le_bytes())
            .ok_or(EFAULT)?;
        if status != 0 {
            ready += 1;
        }
    }
    Ok(ready)
}

struct SelectResult {
    ready: i64,
    read: [u8; 128],
    write: [u8; 128],
    except: [u8; 128],
}

impl SelectResult {
    fn new() -> Self {
        Self {
            ready: 0,
            read: [0; 128],
            write: [0; 128],
            except: [0; 128],
        }
    }
}

fn bit(bits: &[u8; 128], fd: u64) -> bool {
    bits[fd as usize / 8] & (1u8 << (fd % 8) as u32) != 0
}

fn set_bit(bits: &mut [u8; 128], fd: u64) {
    bits[fd as usize / 8] |= 1u8 << (fd % 8) as u32;
}

fn select_width(f: &TrapFrame) -> Result<usize, i64> {
    let nfds = f.rdi as u32 as i32;
    if !(0..=1024).contains(&nfds) {
        return Err(EINVAL);
    }
    Ok((nfds as usize).div_ceil(8))
}

fn copy_select_set(img: &UserImage, ptr: u64, width: usize) -> Result<[u8; 128], i64> {
    let mut bits = [0; 128];
    if ptr != 0 && width != 0 && !img.copy_from_user(ptr, &mut bits[..width]) {
        return Err(EFAULT);
    }
    Ok(bits)
}

// Evaluate select without writing back. A blocked call can therefore retry
// with the caller's original sets after the network pump wakes it.
fn select_fds(
    img: &UserImage,
    files: &Files,
    pipes: &Pipes,
    stdin_ready: bool,
    f: &TrapFrame,
) -> Result<SelectResult, i64> {
    let width = select_width(f)?;
    let nfds = (f.rdi as u32 as i32) as u64;
    let read = copy_select_set(img, f.rsi, width)?;
    let write = copy_select_set(img, f.rdx, width)?;
    let except = copy_select_set(img, f.r10, width)?;
    let mut result = SelectResult::new();
    for fd in 0..nfds {
        let want_read = f.rsi != 0 && bit(&read, fd);
        let want_write = f.rdx != 0 && bit(&write, fd);
        let want_except = f.r10 != 0 && bit(&except, fd);
        if !want_read && !want_write && !want_except {
            continue;
        }
        let status = descriptor_status(files, pipes, stdin_ready, fd as i32, 5)?;
        if status & 32 != 0 {
            return Err(vfs::EBADF);
        }
        let failed = status & (8 | 16) != 0;
        // Linux counts every bit set across all three returned sets, so one
        // descriptor can contribute up to three to the total.
        if want_read && (failed || status & 1 != 0) {
            set_bit(&mut result.read, fd);
            result.ready += 1;
        }
        if want_write && (failed || status & 4 != 0) {
            set_bit(&mut result.write, fd);
            result.ready += 1;
        }
        if want_except && status & 2 != 0 {
            set_bit(&mut result.except, fd);
            result.ready += 1;
        }
    }
    Ok(result)
}

fn write_select(img: &UserImage, f: &TrapFrame, result: &SelectResult) -> Result<(), i64> {
    let width = select_width(f)?;
    for (ptr, bits) in [
        (f.rsi, &result.read),
        (f.rdx, &result.write),
        (f.r10, &result.except),
    ] {
        if ptr != 0 && width != 0 && img.copy_to_user(ptr, &bits[..width]).is_none() {
            return Err(EFAULT);
        }
    }
    Ok(())
}

fn select_timeout(img: &UserImage, f: &TrapFrame) -> Result<Option<u64>, i64> {
    if f.r8 == 0 {
        return Ok(None);
    }
    let mut bytes = [0; 16];
    if !img.copy_from_user(f.r8, &mut bytes) {
        return Err(EFAULT);
    }
    let secs = i64::from_le_bytes(bytes[..8].try_into().unwrap());
    let usecs = i64::from_le_bytes(bytes[8..].try_into().unwrap());
    if secs < 0 || !(0..1_000_000).contains(&usecs) {
        return Err(EINVAL);
    }
    let ms = (secs as u64)
        .saturating_mul(1000)
        .saturating_add((usecs as u64).div_ceil(1000));
    Ok(Some(ms))
}

fn finish_select(img: &UserImage, f: &TrapFrame, result: SelectResult) -> Result<i64, i64> {
    write_select(img, f, &result)?;
    Ok(result.ready)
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
        54 if f.rsi == 1 && f.rdx == 2 => {
            if f.r8 < 4 {
                return Err(EINVAL);
            }
            let mut value = [0; 4];
            if !img.copy_from_user(f.r10, &mut value) {
                return Err(EFAULT);
            }
            Ok(0)
        }
        54 => Err(-92),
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
        let task = &mut self.tasks[self.current];
        if matches!(f.rax, 7 | 23) {
            let (img, files, stdin_ready) = {
                let task = &self.tasks[self.current];
                (
                    task.image.as_ref()?,
                    task.files.as_ref()?,
                    task.stdin_offset < task.stdin.len(),
                )
            };
            if f.rax == 7 {
                let result = poll_fds(img, files, &self.pipes, stdin_ready, f);
                let timeout = f.rdx as i32;
                if result == Ok(0) && timeout != 0 {
                    let until = if timeout < 0 {
                        u64::MAX
                    } else {
                        pic_pit::uptime_ms().saturating_add(timeout as u64)
                    };
                    return Some(self.switch(rsp, TaskState::Inet(until)));
                }
                f.rax = abi(result);
                return Some(rsp);
            }
            let result = select_fds(img, files, &self.pipes, stdin_ready, f);
            let timeout = match select_timeout(img, f) {
                Ok(timeout) => timeout,
                Err(error) => {
                    f.rax = abi(Err(error));
                    return Some(rsp);
                }
            };
            if matches!(result, Ok(ref ready) if ready.ready == 0) && timeout != Some(0) {
                let until = match timeout {
                    None => u64::MAX,
                    Some(ms) => pic_pit::uptime_ms().saturating_add(ms),
                };
                return Some(self.switch(rsp, TaskState::Inet(until)));
            }
            f.rax = abi(result.and_then(|ready| finish_select(img, f, ready)));
            return Some(rsp);
        }
        if f.rax == 41 {
            f.rax = abi(open(task.files.as_mut()?, f));
            return Some(rsp);
        }
        if matches!(f.rax, 44 | 45) {
            let ends = task
                .files
                .as_ref()
                .map(|files| files.endpoints(f.rdi));
            let end = ends.and_then(|[read, write]| {
                if read.is_some() && write.is_some() {
                    if f.rax == 44 { write } else { read }
                } else {
                    None
                }
            });
            if let Some(end) = end {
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
        let Scheduler { pipes, tasks, .. } = &mut *sched;
        for task in tasks {
            let TaskState::Inet(deadline) = task.state else {
                continue;
            };
            let f = unsafe { &mut *(task.saved_rsp as *mut TrapFrame) };
            if matches!(f.rax, 7 | 23) {
                let img = task.image.as_ref().unwrap();
                let files = task.files.as_ref().unwrap();
                let stdin_ready = task.stdin_offset < task.stdin.len();
                if f.rax == 7 {
                    let result = poll_fds(img, files, pipes, stdin_ready, f);
                    if result == Ok(0) && now < deadline {
                        continue;
                    }
                    f.rax = abi(result);
                    task.state = TaskState::Ready;
                    continue;
                }
                let result = select_fds(img, files, pipes, stdin_ready, f);
                if matches!(result, Ok(ref ready) if ready.ready == 0) && now < deadline {
                    continue;
                }
                f.rax = abi(result.and_then(|ready| finish_select(img, f, ready)));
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

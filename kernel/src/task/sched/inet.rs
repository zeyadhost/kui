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
        } else if let Some(h) = files.inet(fd as u64) {
            h.lock().poll(events)
        } else if let Some(listener) = files.unix_listener(fd as u64) {
            if listener.lock().pending.is_empty() {
                0
            } else {
                events & 1
            }
        } else if let Some(pty) = files.pty(fd as u64) {
            pty.poll(events)
        } else {
            let [read, write] = files.endpoints(fd as u64);
            let mut status = 0;
            if let Some(end) = read {
                status |= pipes.poll(end, events);
            }
            if let Some(end) = write {
                status |= pipes.poll(end, events);
            }
            if status == 0 && read.is_none() && write.is_none() {
                if files.local_handle(fd as u64).is_some() {
                    events & 5
                } else if !files.valid(fd as u64) {
                    32
                } else {
                    return Err(-95);
                }
            } else {
                status
            }
        };
        img.copy_to_user(p + 6, &status.to_le_bytes())
            .ok_or(EFAULT)?;
        if status != 0 {
            ready += 1;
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
        let task = &mut self.tasks[self.current];
        if f.rax == 7 {
            let result = poll_fds(task.image.as_ref()?, task.files.as_ref()?, &self.pipes, f);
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
        if f.rax == 41 {
            f.rax = abi(open(task.files.as_mut()?, f));
            return Some(rsp);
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
        // Poll shared pipe state while mutating disjoint task slots.
        let pipes = unsafe { &*(&sched.pipes as *const Pipes) };
        for task in &mut sched.tasks {
            let TaskState::Inet(deadline) = task.state else {
                continue;
            };
            let f = unsafe { &mut *(task.saved_rsp as *mut TrapFrame) };
            if f.rax == 7 {
                let result = poll_fds(
                    task.image.as_ref().unwrap(),
                    task.files.as_ref().unwrap(),
                    pipes,
                    f,
                );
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

//! Only the dispatcher runs on CPU 0. Each pipe endpoint has one owner,
//! so dropping a process also delivers EOF or EPIPE to its peer.
use super::super::usb_browser::Browser;
use super::{
    image, Process, SYS_CLOSE, SYS_GETPID, SYS_IOCTL, SYS_OPEN, SYS_READ, SYS_WRITE, TIOCGWINSZ,
};
use spin::Mutex;

const EBADF: i64 = -9;
const EFAULT: i64 = -14;
#[allow(dead_code)]
#[path = "../../../pipe.rs"]
mod pipe;
static PIPES: Mutex<pipe::Pipes> = Mutex::new(pipe::Pipes::new());

pub(super) struct Endpoint(pipe::End);

impl Drop for Endpoint {
    fn drop(&mut self) {
        PIPES.lock().close(self.0);
    }
}

impl Process {
    pub(super) fn connect(&mut self, next: &mut Self) -> Result<(), i64> {
        let (reader, writer) = PIPES.lock().pair(false)?;
        self.output = Some(Endpoint(writer));
        next.input = Some(Endpoint(reader));
        Ok(())
    }

    pub fn runnable(&self) -> bool {
        if !self.blocked {
            return true;
        }
        let reading = self.ctx.r[0] == SYS_READ;
        let events = if reading { 1 } else { 4 };
        let end = if reading { &self.input } else { &self.output };
        match end {
            Some(pipe) => PIPES.lock().poll(pipe.0, events) != 0,
            None => self.slave.poll(events) != 0,
        }
    }

    pub(super) fn syscall(&mut self, browser: &mut Browser) -> Result<i64, i64> {
        let r = &self.ctx.r;
        let fd = r[3];
        let addr = r[4] as usize;
        let len = r[5].min(image::PAGE as u64) as usize;
        match r[0] {
            SYS_READ if matches!(fd, 1 | 2) => Err(EBADF),
            SYS_WRITE if fd == 0 => Err(EBADF),
            SYS_READ | SYS_WRITE if fd <= 2 && len == 0 => Ok(0),
            SYS_READ => {
                let dst = self.image.buffer(addr, len, true)?;
                if fd >= 3 {
                    return self.files.read(fd, dst);
                }
                let copy = |bytes: &[u8]| {
                    dst[..bytes.len()].copy_from_slice(bytes);
                    true
                };
                match &self.input {
                    Some(reader) => PIPES.lock().read(reader.0, len, copy),
                    None => self.slave.read(len, false, copy),
                }
            }
            SYS_WRITE => {
                let src = self.image.buffer(addr, len, false)?;
                if fd >= 3 {
                    return self.files.write(fd, src);
                }
                if let (1, Some(writer)) = (fd, &self.output) {
                    return PIPES.lock().write(writer.0, len, |out| {
                        out.copy_from_slice(&src[..out.len()]);
                        true
                    });
                }
                self.slave.write(src)
            }
            SYS_OPEN => {
                let path = self.image.c_string(fd as usize, 1024)?;
                self.files.open(browser, path, r[4])
            }
            SYS_CLOSE => self.files.close(browser, fd),
            SYS_GETPID => Ok(self.pid as i64),
            SYS_IOCTL if fd > 2 => Err(EBADF),
            SYS_IOCTL
                if (fd == 0 && self.input.is_some()) || (fd == 1 && self.output.is_some()) =>
            {
                Err(-25)
            }
            SYS_IOCTL if r[4] == TIOCGWINSZ => {
                let dst = self.image.buffer(r[5] as usize, 8, true)?;
                for (out, n) in dst.chunks_exact_mut(2).zip(self.slave.size()) {
                    out.copy_from_slice(&n.to_be_bytes());
                }
                Ok(0)
            }
            _ => Err(-38),
        }
    }
}

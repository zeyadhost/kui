//! Per-job graphics. A local process can replace its own immutable surface
//! and sample input routed to that window. No user mappings of scanout or
//! other processes' pixels, and no drawing while holding the scheduler lock.
use super::*;
use alloc::sync::Arc;
pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 144;
const BYTES: usize = WIDTH * HEIGHT * 4;
pub(super) struct Surface {
    pixels: Arc<Vec<u8>>,
    pointer: [i32; 3],
    key: i32,
}
impl TaskSlot {
    pub(super) fn surface_call(&mut self, f: &TrapFrame) -> Result<i64, i64> {
        let tty = self.tty.as_mut().ok_or(-25i64)?;
        if tty.binding.shell || !self.files.as_ref().is_some_and(|fs| fs.local) {
            return Err(-1);
        }
        let image = self.image.as_ref().ok_or(vfs::EFAULT)?;
        match f.rdi {
            0 => {
                if f.rdx != BYTES as u64 {
                    return Err(vfs::EINVAL);
                }
                let mut data = Vec::new();
                data.try_reserve_exact(BYTES).map_err(|_| -12i64)?;
                data.resize(BYTES, 0);
                if !image.copy_from_user(f.rsi, &mut data) {
                    return Err(vfs::EFAULT);
                }
                let pixels = Arc::new(data);
                if let Some(surface) = &mut tty.surface {
                    surface.pixels = pixels
                } else {
                    tty.surface = Some(Surface {
                        pixels,
                        pointer: [-1, -1, 0],
                        key: 0,
                    });
                }
            }
            1 => {
                let surface = tty.surface.as_mut().ok_or(-19i64)?;
                let [x, y, buttons] = surface.pointer;
                let bytes = [x, y, buttons, surface.key].map(i32::to_le_bytes);
                image
                    .copy_to_user(f.rsi, bytes.as_flattened())
                    .ok_or(vfs::EFAULT)?;
                surface.key = 0;
            }
            _ => return Err(vfs::EINVAL),
        }
        Ok(0)
    }
}
pub fn windows() -> Vec<(u32, String)> {
    gdt_idt::without_interrupts(|| {
        SCHED
            .lock()
            .tasks
            .iter()
            .filter(|t| {
                t.state != TaskState::Exited
                    && t.tty.as_ref().is_some_and(|tty| tty.surface.is_some())
            })
            .map(|t| (t.pid, t.name.clone()))
            .collect()
    })
}
pub fn frame(pid: u32, pointer: [i32; 3]) -> Option<Arc<Vec<u8>>> {
    with_task(pid, |t| {
        let surface = t.tty.as_mut()?.surface.as_mut()?;
        surface.pointer = pointer;
        Some(surface.pixels.clone())
    })?
}
pub fn key(pid: u32, code: i32) {
    with_task(pid, |t| {
        if let Some(surface) = t.tty.as_mut().and_then(|tty| tty.surface.as_mut()) {
            surface.key = code;
        }
    });
}

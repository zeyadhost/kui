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
    keys: alloc::collections::VecDeque<i32>,
    size: [usize; 2],
    viewport: [i32; 2],
}
impl TaskSlot {
    pub(super) fn surface_call(&mut self, f: &TrapFrame) -> Result<i64, i64> {
        let tty = self.tty.as_mut().ok_or(-25i64)?;
        if tty.binding.shell || !self.files.as_ref().is_some_and(|fs| fs.local) {
            return Err(-1);
        }
        let image = self.image.as_ref().ok_or(vfs::EFAULT)?;
        let id = if f.rdi < 2 { 0 } else { f.rdx as usize };
        let slot = tty.surfaces.get_mut(id).ok_or(vfs::EINVAL)?;
        match f.rdi {
            0 | 2 => {
                let size = if f.rdi == 0 {
                    [WIDTH, HEIGHT]
                } else {
                    [f.r10 as usize, f.r8 as usize]
                };
                let [w, h] = size;
                if !(1..=640).contains(&w)
                    || !(1..=480).contains(&h)
                    || (f.rdi == 0 && f.rdx != BYTES as u64)
                {
                    return Err(vfs::EINVAL);
                }
                let bytes = w * h * 4;
                let mut data = Vec::new();
                data.try_reserve_exact(bytes).map_err(|_| -12i64)?;
                data.resize(bytes, 0);
                if !image.copy_from_user(f.rsi, &mut data) {
                    return Err(vfs::EFAULT);
                }
                let pixels = Arc::new(data);
                if let Some(surface) = slot {
                    surface.size = size;
                    surface.pixels = pixels
                } else {
                    *slot = Some(Surface {
                        size,
                        viewport: [0, 0],
                        pixels,
                        pointer: [-1, -1, 0],
                        keys: alloc::collections::VecDeque::new(),
                    });
                }
            }
            4 => {
                *slot = None;
            }
            5 => {
                let dims = slot.as_ref().ok_or(-19i64)?.viewport.map(i32::to_le_bytes);
                image
                    .copy_to_user(f.rsi, dims.as_flattened())
                    .ok_or(vfs::EFAULT)?;
            }
            1 | 3 => {
                let surface = slot.as_mut().ok_or(-19i64)?;
                let [x, y, buttons] = surface.pointer;
                let bytes = [x, y, buttons, surface.keys.front().copied().unwrap_or(0)]
                    .map(i32::to_le_bytes);
                image
                    .copy_to_user(f.rsi, bytes.as_flattened())
                    .ok_or(vfs::EFAULT)?;
                surface.keys.pop_front();
            }
            _ => return Err(vfs::EINVAL),
        }
        Ok(0)
    }
}
pub type Id = (u32, u8);
pub fn windows() -> Vec<(Id, String)> {
    gdt_idt::without_interrupts(|| {
        let sched = SCHED.lock();
        let mut windows = Vec::new();
        for t in sched.tasks.iter().filter(|t| t.state != TaskState::Exited) {
            if let Some(tty) = &t.tty {
                for (i, s) in tty.surfaces.iter().enumerate() {
                    if s.is_some() {
                        windows.push(((t.pid, i as u8), t.name.clone()));
                    }
                }
            }
        }
        windows
    })
}
pub fn frame(
    (pid, id): Id,
    viewport: [i32; 2],
    input: impl FnOnce([usize; 2]) -> [i32; 3],
) -> Option<Arc<Vec<u8>>> {
    with_task(pid, |t| {
        let s = t.tty.as_mut()?.surfaces.get_mut(id as usize)?.as_mut()?;
        s.viewport = viewport;
        s.pointer = input(s.size);
        Some(s.pixels.clone())
    })?
}
pub fn key((pid, id): Id, code: i32) {
    with_task(pid, |t| {
        if let Some(s) = t
            .tty
            .as_mut()
            .and_then(|tty| tty.surfaces[id as usize].as_mut())
        {
            if s.keys.len() < 32 {
                s.keys.push_back(code);
            }
        }
    });
}
pub fn close((pid, id): Id) {
    // A window already withdrawn by the client must not end the job.
    let last = with_task(pid, |t| {
        let slots = &mut t.tty.as_mut().unwrap().surfaces;
        slots[id as usize].take().is_some() && slots.iter().all(Option::is_none)
    });
    if last == Some(true) {
        crate::task::kill_user(pid);
    }
}

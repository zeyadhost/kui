//! Per-job graphics. A local process can replace its own immutable surface
//! and sample input routed to that window. No user mappings of scanout or
//! other processes' pixels, and no drawing while holding the scheduler lock.
use super::*;
use alloc::string::String;
use alloc::sync::Arc;
pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 144;
const BYTES: usize = WIDTH * HEIGHT * 4;
// The extended poll appends desktop state to the original four input words.
pub const TEAL: i32 = 1;
pub const FOCUSED: i32 = 2;
pub const BORDERLESS: u32 = 1;
pub struct Input {
    pub pointer: [i32; 3],
    pub flags: i32,
    pub press: [i32; 2],
    pub wheel: i32,
}
pub(super) struct Surface {
    pixels: Arc<Vec<u8>>,
    input: Input,
    wheel: i32,
    themed: bool,
    raw_input: bool,
    keys: alloc::collections::VecDeque<i32>,
    raw_keys: alloc::collections::VecDeque<u32>,
    raw_down: [u64; 8],
    raise_requested: bool,
    window_flags: u32,
    size: [usize; 2],
    viewport: [i32; 2],
    title: String,
}
impl TaskSlot {
    pub(super) fn surface_call(&mut self, f: &TrapFrame) -> Result<i64, i64> {
        let tty = self.tty.as_mut().ok_or(-25i64)?;
        if tty.binding.shell || !self.files.as_ref().is_some_and(|fs| fs.local) {
            return Err(-1);
        }
        let image = self.image.as_ref().ok_or(vfs::EFAULT)?;
        let id = if f.rdi < 2 { 0 } else { f.rdx as usize };
        if id >= 4 {
            return Err(vfs::EINVAL);
        }
        if f.rdi == 10 {
            tty.surface_flags[id] = f.rsi as u32;
            if let Some(surface) = tty.surfaces.get_mut(id).and_then(Option::as_mut) {
                surface.window_flags = f.rsi as u32;
            }
            return Ok(0);
        }
        let pending_flags = tty.surface_flags.get(id).copied().unwrap_or(0);
        let slot = tty.surfaces.get_mut(id).ok_or(vfs::EINVAL)?;
        match f.rdi {
            0 | 2 => {
                let size = if f.rdi == 0 {
                    [WIDTH, HEIGHT]
                } else {
                    [f.r10 as usize, f.r8 as usize]
                };
                let [w, h] = size;
                if !(1..=1920).contains(&w)
                    || !(1..=1080).contains(&h)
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
                        input: Input {
                            pointer: [-1, -1, 0],
                            flags: 0,
                            press: [-1, -1],
                            wheel: 0,
                        },
                        wheel: 0,
                        themed: false,
                        raw_input: false,
                        keys: alloc::collections::VecDeque::new(),
                        raw_keys: alloc::collections::VecDeque::new(),
                        raw_down: [0; 8],
                        raise_requested: false,
                        window_flags: pending_flags,
                        title: String::new(),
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
            8 => {
                let mut raw = [0u8; 96];
                if !image.copy_from_user(f.rsi, &mut raw) {
                    return Err(vfs::EFAULT);
                }
                let len = raw.iter().position(|&b| b == 0).ok_or(vfs::EINVAL)?;
                if len == 0 {
                    return Err(vfs::EINVAL);
                }
                let mut title = String::from_utf8_lossy(&raw[..len]).into_owned();
                title.retain(|ch| !ch.is_control());
                if title.is_empty() {
                    return Err(vfs::EINVAL);
                }
                slot.as_mut().ok_or(-19i64)?.title = title;
            }
            9 => {
                slot.as_mut().ok_or(-19i64)?.raise_requested = true;
            }
            1 | 3 | 6 | 7 => {
                let surface = slot.as_mut().ok_or(-19i64)?;
                let [x, y, buttons] = surface.input.pointer;
                let [px, py] = surface.input.press;
                let key = surface.keys.front().copied().unwrap_or(0);
                let raw_key = surface.raw_keys.front().copied().unwrap_or(0) as i32;
                let modifiers = i32::from(crate::drivers::ps2::modifiers());
                let wheel = surface.wheel;
                let words: &[i32] = match f.rdi {
                    6 => &[x, y, buttons, key, surface.input.flags, px, py, wheel],
                    7 => &[
                        x,
                        y,
                        buttons,
                        key,
                        surface.input.flags,
                        px,
                        py,
                        raw_key,
                        modifiers,
                        wheel,
                    ],
                    _ => &[x, y, buttons, key],
                };
                let mut bytes = [0u8; 40];
                for (i, w) in words.iter().enumerate() {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
                }
                image
                    .copy_to_user(f.rsi, &bytes[..words.len() * 4])
                    .ok_or(vfs::EFAULT)?;
                surface.themed |= f.rdi >= 6;
                surface.raw_input |= f.rdi == 7;
                surface.keys.pop_front();
                if f.rdi >= 6 {
                    surface.wheel = 0;
                }
                if f.rdi == 7 {
                    surface.raw_keys.pop_front();
                }
            }
            _ => return Err(vfs::EINVAL),
        }
        Ok(0)
    }
}
pub type Id = (u32, u8);
pub fn windows() -> Vec<(Id, String, bool, [usize; 2], String)> {
    gdt_idt::without_interrupts(|| {
        let sched = SCHED.lock();
        let mut windows = Vec::new();
        for t in sched.tasks.iter().filter(|t| t.state != TaskState::Exited) {
            if let Some(tty) = &t.tty {
                for (i, s) in tty.surfaces.iter().enumerate() {
                    if let Some(surface) = s {
                        let custom = !surface.title.is_empty();
                        let title = if custom {
                            surface.title.clone()
                        } else {
                            t.name.clone()
                        };
                        windows.push(((t.pid, i as u8), title, custom, surface.size, t.name.clone()));
                    }
                }
            }
        }
        windows
    })
}
pub fn take_raise((pid, id): Id) -> bool {
    with_task(pid, |t| {
        t.tty
            .as_mut()
            .and_then(|tty| tty.surfaces.get_mut(id as usize))
            .and_then(Option::as_mut)
            .is_some_and(|surface| core::mem::take(&mut surface.raise_requested))
    }) == Some(true)
}

pub fn window_flags((pid, id): Id) -> u32 {
    with_task(pid, |t| {
        t.tty.as_ref().map_or(0, |tty| {
            tty.surfaces
                .get(id as usize)
                .and_then(Option::as_ref)
                .map_or_else(|| tty.surface_flags.get(id as usize).copied().unwrap_or(0), |surface| surface.window_flags)
        })
    })
    .unwrap_or(0)
}

pub fn frame(
    (pid, id): Id,
    viewport: [i32; 2],
    input: impl FnOnce([usize; 2], bool) -> Input,
) -> Option<Arc<Vec<u8>>> {
    with_task(pid, |t| {
        let s = t.tty.as_mut()?.surfaces.get_mut(id as usize)?.as_mut()?;
        s.viewport = viewport;
        let next = input(s.size, s.themed);
        if next.flags & FOCUSED != 0 {
            s.wheel = s.wheel.saturating_add(next.wheel).clamp(-64, 64);
        } else {
            s.wheel = 0;
        }
        s.input = next;
        Some(s.pixels.clone())
    })?
}
pub fn raw_input((pid, id): Id) -> bool {
    with_task(pid, |t| {
        t.tty
            .as_ref()
            .and_then(|tty| tty.surfaces.get(id as usize))
            .and_then(Option::as_ref)
            .is_some_and(|surface| surface.raw_input)
    }) == Some(true)
}

pub fn raw_key((pid, id): Id, code: u32) {
    with_task(pid, |t| {
        if let Some(s) = t
            .tty
            .as_mut()
            .and_then(|tty| tty.surfaces[id as usize].as_mut())
        {
            if code == 0 {
                s.release_keys();
                return;
            }
            let index = (code & 0x1ff) as usize / 64;
            let bit = 1u64 << (code & 63);
            if code & 0x200 != 0 {
                // Bound queued presses, but always reserve room for their
                // releases. A press skipped here cannot get stuck later.
                if s.raw_keys.len() >= 64 || s.raw_down[index] & bit != 0 {
                    return;
                }
                s.raw_down[index] |= bit;
            } else {
                if s.raw_down[index] & bit == 0 {
                    return;
                }
                s.raw_down[index] &= !bit;
            }
            s.raw_keys.push_back(code);
        }
    });
}

impl Surface {
    fn release_keys(&mut self) {
        for (word, bits) in self.raw_down.iter_mut().enumerate() {
            while *bits != 0 {
                self.raw_keys
                    .push_back(word as u32 * 64 + bits.trailing_zeros());
                *bits &= *bits - 1;
            }
        }
        self.input.pointer = [-1, -1, 0];
        self.wheel = 0;
    }
}

pub fn release_raw_keys((pid, id): Id) {
    with_task(pid, |t| {
        if let Some(s) = t
            .tty
            .as_mut()
            .and_then(|tty| tty.surfaces[id as usize].as_mut())
        {
            s.release_keys();
        }
    });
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

// The GPU syscall sleeps until the desktop has copied the batch. No
// scheduler or user-image lock is held while the renderer is running.
fn batch(t: &TaskSlot, f: &TrapFrame) -> Result<Vec<u32>, i64> {
    let image = t.image.as_ref().ok_or(vfs::EFAULT)?;
    let mut head = [0u8; 144];
    if !image.copy_from_user(f.rdi, &mut head) {
        return Err(vfs::EFAULT);
    }
    let word = |i: usize| u32::from_le_bytes(head[i * 4..i * 4 + 4].try_into().unwrap()) as usize;
    let (w, h, n, vbo) = (word(0), word(1), word(2), word(3));
    if !(1..=640).contains(&w)
        || !(1..=480).contains(&h)
        || !(3..=196608).contains(&n)
        || n % 3 != 0
        || vbo > 2
    {
        return Err(vfs::EINVAL);
    }
    let reuse = vbo == 2 && crate::drivers::gpu::cached(t.pid);
    let len = 36 + if reuse { 0 } else { n * 6 };
    let mut words = Vec::<u32>::new();
    words.try_reserve_exact(len).map_err(|_| -12i64)?;
    words.resize(len, 0);
    let dst = unsafe { core::slice::from_raw_parts_mut(words.as_mut_ptr().cast::<u8>(), len * 4) };
    dst[..144].copy_from_slice(&head);
    if !reuse && !image.copy_from_user(f.rsi, &mut dst[144..]) {
        return Err(vfs::EFAULT);
    }
    Ok(words)
}
pub fn poll_gpu() {
    use core::sync::atomic::{AtomicU32, Ordering};
    static LAST: AtomicU32 = AtomicU32::new(0);
    let pending = gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        let last = LAST.load(Ordering::Relaxed);
        let t = sched
            .tasks
            .iter_mut()
            .filter(|t| t.state == TaskState::Gpu && !t.stopped)
            .min_by_key(|t| (t.pid <= last, t.pid))?;
        LAST.store(t.pid, Ordering::Relaxed);
        let f = unsafe { *(t.saved_rsp as *const TrapFrame) };
        gpu_trace!("batch", t.pid);
        match batch(t, &f) {
            Ok(words) => Some((t.pid, f.rdx, words)),
            Err(e) => {
                t.resume(e);
                None
            }
        }
    });
    let Some((pid, addr, words)) = pending else {
        return;
    };
    let mut pixels = alloc::vec![0u8;(words[0]*words[1]*4) as usize];
    let ok = crate::drivers::gpu::draw(pid, &words, &mut pixels);
    with_task(pid, |t| {
        if t.state != TaskState::Gpu {
            return;
        }
        let result = if !ok {
            -5
        } else if t
            .image
            .as_ref()
            .and_then(|img| img.copy_to_user(addr, &pixels))
            .is_none()
        {
            vfs::EFAULT
        } else {
            0
        };
        t.resume(result);
        gpu_trace!("ready", pid);
    });
}

//! QEMU ivshmem transport for the optional Vulkan and GLES renderer.
//! Only the desktop task calls submit. The guest owns the request until
//! publication and the renderer owns the result until acknowledgement.
use super::pci::PciDevice;
use crate::{
    arch::pic_pit,
    gfx::Rect,
    mm::{hhdm_offset, paging},
};
use alloc::vec::Vec;
use core::{
    ptr,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use spin::Once;

const MAGIC: u32 = 0x4b475031;
const REQUEST: usize = 4096;
const RESULT: usize = 24 << 20;
const SIZE: usize = 32 << 20;
const MAX_WORDS: usize = (RESULT - REQUEST) / 4;
const MAX_PIXELS: usize = (SIZE - RESULT) / 4;
const HEADER: usize = 512;
static BASE: Once<usize> = Once::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
static SEQUENCE: AtomicU32 = AtomicU32::new(0);
static OWNER: AtomicU32 = AtomicU32::new(0);
static VERIFIED: AtomicBool = AtomicBool::new(false);

pub fn init(devices: &[PciDevice]) {
    for dev in devices
        .iter()
        .filter(|d| (d.vendor_id, d.device_id) == (0x1af4, 0x1110))
    {
        let ram = dev.read_bar(2);
        if ram.is_io || ram.base == 0 || ram.base % (SIZE as u64) != 0 {
            continue;
        }
        let Some(base) = ram
            .base
            .checked_add(hhdm_offset())
            .filter(|a| a.checked_add(SIZE as u64).is_some())
        else {
            continue;
        };
        // ivshmem is coherent shared RAM, not a register aperture.
        if !paging::map_page(paging::kernel_cr3(), base, ram.base, paging::PTE_WRITABLE)
            || unsafe { ptr::read_volatile(base as *const u32) } != MAGIC
        {
            continue;
        }
        for off in (4096..SIZE as u64).step_by(4096) {
            if !paging::map_page(
                paging::kernel_cr3(),
                base + off,
                ram.base + off,
                paging::PTE_WRITABLE,
            ) {
                return;
            }
        }
        BASE.call_once(|| base as usize);
        ACTIVE.store(true, Ordering::Release);
        crate::serial_println!("[gpu] shared Vulkan/GLES renderer attached");
        break;
    }
}
pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

fn submit(op: u32, words: &[u32], pixels: &mut [u8]) -> bool {
    if !active() || words.len() > MAX_WORDS || pixels.len() > SIZE - RESULT {
        return false;
    }
    let Some(&base) = BASE.get() else {
        return false;
    };
    let seq = SEQUENCE.fetch_add(1, Ordering::Relaxed) % (u32::MAX - 1) + 1;
    gpu_trace!("send", ((seq as u64) << 8) | op as u64);
    let field = |i: usize| unsafe { &*((base + i * 4) as *const AtomicU32) };
    unsafe {
        ptr::copy_nonoverlapping(words.as_ptr(), (base + REQUEST) as *mut u32, words.len());
    }
    field(3).store(op, Ordering::Relaxed);
    field(4).store(words.len() as u32, Ordering::Relaxed);
    gpu_trace!("publish", words.len() * 4);
    field(1).store(seq, Ordering::Release);
    let start = pic_pit::uptime_ms();
    while field(2).load(Ordering::Acquire) != seq {
        if pic_pit::uptime_ms().saturating_sub(start) > 750 {
            ACTIVE.store(false, Ordering::Release);
            crate::serial_println!("[gpu] renderer timed out, returning to CPU");
            return false;
        }
        core::hint::spin_loop();
    }
    gpu_trace!("ack", pixels.len());
    if field(5).load(Ordering::Relaxed) != 1 {
        return false;
    }
    unsafe {
        ptr::copy_nonoverlapping(
            (base + RESULT) as *const u8,
            pixels.as_mut_ptr(),
            pixels.len(),
        );
    }
    gpu_trace!("received", seq);
    true
}

pub struct Layers {
    words: Vec<u32>,
    screen: Rect,
}
impl Layers {
    pub fn start(w: i32, h: i32, background: &[u32], rects: &[Rect]) -> Option<Self> {
        if !active()
            || rects.len() > 64
            || w <= 0
            || h <= 0
            || w > 4096
            || h > 4096
            || background.len() != w as usize * h as usize
            || background.len() > MAX_PIXELS
        {
            return None;
        }
        let screen = Rect::new(0, 0, w, h);
        let required = HEADER
            + background.len()
            + rects
                .iter()
                .filter_map(|r| screen.intersect(*r))
                .map(|r| (r.w * r.h) as usize)
                .sum::<usize>();
        if required > MAX_WORDS {
            return None;
        }
        let mut words = Vec::new();
        words.try_reserve_exact(required).ok()?;
        words.resize(HEADER, 0);
        words[0] = w as u32;
        words[1] = h as u32;
        words.extend_from_slice(background);
        Some(Self { words, screen })
    }
    pub fn capture(&mut self, rect: Rect, back: &[u32]) {
        let Some(r) = self.screen.intersect(rect) else {
            return;
        };
        let at = 4 + self.words[2] as usize * 5;
        let pos = self.words.len() as u32;
        self.words[at..at + 5]
            .copy_from_slice(&[r.x as u32, r.y as u32, r.w as u32, r.h as u32, pos]);
        self.words[2] += 1;
        for y in r.y..r.y + r.h {
            let start = (y * self.screen.w + r.x) as usize;
            self.words
                .extend_from_slice(&back[start..start + r.w as usize]);
        }
    }
    pub fn finish(self, back: &mut [u32]) -> bool {
        let bytes = unsafe {
            core::slice::from_raw_parts_mut(back.as_mut_ptr().cast(), core::mem::size_of_val(back))
        };
        if !submit(1, &self.words, bytes) {
            return false;
        }
        if !VERIFIED.swap(true, Ordering::Relaxed) {
            crate::serial_println!("[gpu] Vulkan composed {} layers", self.words[2]);
        }
        true
    }
}

// One cached VBO across all clients. A change of owner forces a fresh
// upload. The caller's PID comes from the scheduler, never the request.
pub fn draw(pid: u32, request: &[u32], result: &mut [u8]) -> bool {
    let buffered = request[3] != 0;
    let op = if buffered {
        if request.len() == 36 {
            4
        } else {
            3
        }
    } else {
        2
    };
    if op == 4 && OWNER.load(Ordering::Acquire) != pid {
        return false;
    }
    if op == 3 {
        OWNER.store(0, Ordering::Release);
    }
    let ok = submit(op, request, result);
    if ok && op == 3 {
        OWNER.store(pid, Ordering::Release);
    }
    ok
}
pub fn cached(pid: u32) -> bool {
    OWNER.load(Ordering::Acquire) == pid
}

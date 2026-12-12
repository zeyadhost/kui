//! VMware SVGA II legacy command FIFO. Keep the existing 32-bit linear
//! scanout. Queue solid spans and report CPU-written pixels with UPDATE.
use super::pci::PciDevice;
use crate::{
    arch::port::{inl, outl},
    mm::{hhdm_offset, paging},
};
use core::ptr::{read_volatile, write_volatile};
use spin::Mutex;

struct Device {
    io: u16,
    fifo: u64,
    next: usize,
    width: u32,
    height: u32,
    live: bool,
    reported: bool,
    ready_ms: u64,
    address: usize,
}
static GPU: Mutex<Option<Device>> = Mutex::new(None);
const MIN: usize = 4096;
const MAX: usize = 65536;

impl Device {
    fn read(&self, index: u32) -> u32 {
        unsafe {
            outl(self.io, index);
            inl(self.io + 1)
        }
    }
    fn write(&self, index: u32, value: u32) {
        unsafe {
            outl(self.io, index);
            outl(self.io + 1, value);
        }
    }
    fn store(&self, offset: usize, value: u32) {
        unsafe {
            write_volatile((self.fifo + offset as u64) as *mut u32, value);
        }
    }
    fn sync(&mut self) -> bool {
        self.write(21, 1);
        for _ in 0..100000 {
            if self.read(22) == 0 {
                let stop = unsafe { read_volatile((self.fifo + 12) as *const u32) };
                if stop as usize == self.next {
                    return true;
                }
                break;
            }
            core::hint::spin_loop();
        }
        self.live = false;
        false
    }
    fn submit(&mut self, words: &[u32]) -> bool {
        if !self.live {
            return false;
        }
        let stop = unsafe { read_volatile((self.fifo + 12) as *const u32) } as usize;
        if !(MIN..MAX).contains(&stop) || stop % 4 != 0 {
            self.live = false;
            return false;
        }
        let free = if stop > self.next {
            stop - self.next
        } else {
            MAX - MIN + stop - self.next
        };
        if free <= words.len() * 4 && !self.sync() {
            return false;
        }
        for &word in words {
            self.store(self.next, word);
            self.next += 4;
            if self.next == MAX {
                self.next = MIN;
            }
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        self.store(8, self.next as u32);
        true
    }
}

pub fn init(devices: &[PciDevice], fb: *mut u32, width: usize, height: usize, pitch: usize) {
    let Some(dev) = devices
        .iter()
        .find(|p| (p.vendor_id, p.device_id, p.class_code) == (0x15ad, 0x0405, 3))
    else {
        return;
    };
    let (ports, ram, queue) = (dev.read_bar(0), dev.read_bar(1), dev.read_bar(2));
    if !ports.is_io
        || !(256..=65531).contains(&ports.base)
        || ram.is_io
        || queue.is_io
        || queue.base == 0
        || fb as u64 != ram.base + hhdm_offset()
        || pitch != width
    {
        return;
    }
    dev.enable_bus_master_io();
    let mut d = Device {
        io: ports.base as u16,
        fifo: 0,
        next: MIN,
        width: width as u32,
        height: height as u32,
        live: true,
        reported: false,
        ready_ms: crate::arch::pic_pit::uptime_ms() + 250,
        address: fb as usize,
    };
    d.write(0, 0x90000002);
    if d.read(0) != 0x90000002
        || d.read(17) & 1 == 0
        || d.read(19) < MAX as u32
        || d.read(15) < (pitch * height * 4) as u32
        || d.read(4) < d.width
        || d.read(5) < d.height
        || d.read(14) != 0
    {
        return;
    }
    d.fifo = paging::map_mmio(queue.base, MAX);
    d.write(2, d.width);
    d.write(3, d.height);
    d.write(7, 32);
    d.write(1, 1);
    for (i, v) in [MIN, MAX, MIN, MIN].into_iter().enumerate() {
        d.store(i * 4, v as u32);
    }
    d.write(20, 1);
    if d.read(12) != 4 * d.width || !d.sync() {
        d.write(1, 0);
        return;
    }
    crate::serial_println!("[video] SVGA II FIFO {}x{}", width, height);
    *GPU.lock() = Some(d);
}
pub fn fill(x: usize, y: usize, span: &[u32]) -> bool {
    if span.len() < 64 {
        return false;
    }
    let mut guard = GPU.lock();
    let Some(gpu) = guard.as_mut() else {
        return false;
    };
    // Let the host display switch to the new mode before using its stride.
    if crate::arch::pic_pit::uptime_ms() < gpu.ready_ms {
        return false;
    }
    if !span.iter().all(|c| *c == span[0]) {
        return false;
    }
    if !gpu.reported {
        // Some virtual displays keep the previous 640 pixel pitch until
        // their first refresh. Only accelerate after a changed pixel in
        // the overlap verifies the actual stride, using a bounded probe.
        if x >= 640 || y == 0 || y >= 400 {
            return false;
        }
        let ptr = gpu.address as *mut u32;
        let i = y * gpu.width as usize + x;
        let old = unsafe { read_volatile(ptr.add(i)) };
        if old == span[0] {
            return false;
        }
        let legacy = y * 640 + x;
        let saved = unsafe { read_volatile(ptr.add(legacy)) };
        if !gpu.submit(&[2, span[0], x as u32, y as u32, 1, 1]) || !gpu.sync() {
            return false;
        }
        if unsafe { read_volatile(ptr.add(i)) } != span[0] {
            unsafe {
                write_volatile(ptr.add(legacy), saved);
            }
            gpu.ready_ms = crate::arch::pic_pit::uptime_ms() + 200;
            return false;
        }
        crate::serial_println!("[video] SVGA II rectangle fill completed");
        gpu.reported = true;
    }
    gpu.submit(&[2, span[0], x as u32, y as u32, span.len() as u32, 1])
}
pub fn update() {
    if let Some(d) = GPU.lock().as_mut() {
        if d.submit(&[1, 0, 0, d.width, d.height]) {
            d.sync();
        }
    }
}

//! Intel HD Audio playback. Discover a stereo DAC directly connected to
//! an output pin. Use the first output stream and a two-entry cyclic BDL.
use super::pci::PciDevice;
use crate::{
    arch::{gdt_idt::without_interrupts, pic_pit},
    mm::{paging, phys_to_virt, pmm},
};
use core::{
    ptr::{read_volatile, write_volatile},
    sync::atomic::{fence, Ordering},
};
use spin::Mutex;

const PCM_PAGES: usize = 64;
const RATE: usize = 48_000;
const FORMAT: u16 = 0x11; // 48 kHz, signed 16-bit, two channels.
static DEVICE: Mutex<Option<Hda>> = Mutex::new(None);

struct Hda {
    base: u64,
    stream: u64,
    ring: u64,
    pcm: u64,
    write: u8,
    read: u8,
    codec: u8,
    stop_ms: u64,
    stream_write: Option<usize>,
    level: u8,
    balance: i8,
}
unsafe fn get<T>(addr: u64) -> T {
    read_volatile(addr as *const T)
}
unsafe fn put<T>(addr: u64, value: T) {
    write_volatile(addr as *mut T, value)
}
fn wait(mut f: impl FnMut() -> bool) -> Option<()> {
    for _ in 0..100_000 {
        if f() {
            return Some(());
        }
        core::hint::spin_loop();
    }
    None
}
fn settle() {
    let start = pic_pit::uptime_ms();
    while pic_pit::uptime_ms().saturating_sub(start) < 2 {
        unsafe {
            core::arch::asm!("hlt", options(nostack, nomem));
        }
    }
}

impl Hda {
    // CORB occupies 1024 bytes. RIRB follows for 2048 bytes, then the BDL.
    unsafe fn start(pci: &PciDevice) -> Option<Self> {
        let bar = pci.read_bar(0);
        if bar.is_io || bar.base == 0 || bar.base & 4095 != 0 {
            return None;
        }
        pci.enable_bus_master_mmio();
        let m = paging::map_mmio(bar.base, 16384);
        let cap = get::<u16>(m);
        if cap == u16::MAX || cap >> 12 == 0 {
            return None;
        }
        let stream = m + 0x80 + 32 * u64::from((cap >> 8) & 15);
        put(m + 0x20, 0u32);
        put(m + 8, 0u32);
        wait(|| get::<u32>(m + 8) & 1 == 0)?;
        settle();
        put(m + 8, 1u32);
        wait(|| get::<u32>(m + 8) & 1 != 0)?;
        settle();
        let codecs = get::<u16>(m + 0x0e) & 0x7fff;
        if codecs == 0 {
            return None;
        }
        put(m + 0x4c, 0u8);
        put(m + 0x5c, 0u8);
        if get::<u8>(m + 0x4e) & 64 == 0 || get::<u8>(m + 0x5e) & 64 == 0 {
            return None;
        }
        let ring = pmm::alloc_dma32(1 + PCM_PAGES)?;
        let pcm = ring + 4096;
        let mut d = Self {
            base: m,
            stream,
            ring,
            pcm,
            write: 0,
            read: 0,
            codec: 0,
            stop_ms: 0,
            stream_write: None,
            level: 75,
            balance: 0,
        };
        put(m + 0x4e, 2u8);
        put(m + 0x5e, 2u8);
        put(m + 0x40, ring as u32);
        put(m + 0x44, 0u32);
        put(m + 0x50, (ring + 1024) as u32);
        put(m + 0x54, 0u32);
        put(m + 0x48, 0u16);
        put(m + 0x4a, 0x8000u16);
        put(m + 0x4a, 0u16);
        put(m + 0x58, 0x8000u16);
        put(m + 0x5a, 1u16);
        put(m + 0x5c, 3u8);
        put(m + 0x4c, 2u8);
        for codec in 0..15 {
            if codecs & (1 << codec) == 0 {
                continue;
            }
            d.codec = codec;
            if let Some((dac, pin)) = d.configure() {
                crate::serial_println!(
                    "[audio] HD Audio codec={} dac={} pin={} 48000 Hz stereo",
                    codec,
                    dac,
                    pin
                );
                return Some(d);
            }
        }
        put(m + 0x4c, 0u8);
        put(m + 0x5c, 0u8);
        if wait(|| get::<u8>(m + 0x4c) & 2 == 0 && get::<u8>(m + 0x5c) & 2 == 0).is_some() {
            pmm::free_contiguous(ring, 1 + PCM_PAGES)
        }
        None
    }

    fn verb(&mut self, nid: u8, command: u32) -> Option<u32> {
        let cmd = u32::from(self.codec) << 28 | u32::from(nid) << 20 | command;
        self.write = self.write.wrapping_add(1);
        unsafe {
            let ring = phys_to_virt(self.ring);
            write_volatile(ring.cast::<u32>().add(usize::from(self.write)), cmd);
            fence(Ordering::SeqCst);
            put(self.base + 0x48, u16::from(self.write));
            for _ in 0..16 {
                wait(|| get::<u16>(self.base + 0x58) as u8 != self.read)?;
                fence(Ordering::Acquire);
                self.read = self.read.wrapping_add(1);
                put(self.base + 0x5d, 5u8);
                let record =
                    read_volatile(ring.add(1024).cast::<u64>().add(usize::from(self.read)));
                if (record >> 32) & 0x1f == u64::from(self.codec) {
                    return Some(record as u32);
                }
            }
        }
        None
    }
    fn nodes(&mut self, nid: u8) -> Option<core::ops::Range<u8>> {
        let range = self.verb(nid, 0xf0004)?;
        let first = (range >> 16) as u8;
        let count = range as u8;
        if first == 0 || count == 0 || count > 64 {
            return None;
        }
        Some(first..first.checked_add(count)?)
    }
    fn configure(&mut self) -> Option<(u8, u8)> {
        for group in self.nodes(0)? {
            if self.verb(group, 0xf0005)? & 0xff != 1 {
                continue;
            }
            self.verb(group, 0x70500)?;
            let nodes = self.nodes(group)?;
            for pin in nodes.clone() {
                let wcaps = self.verb(pin, 0xf0009)?;
                if (wcaps >> 20) & 15 != 4 || self.verb(pin, 0xf000c)? & 16 == 0 {
                    continue;
                }
                let count = self.verb(pin, 0xf000e)?;
                if count == 0 || count > 32 {
                    continue;
                }
                for i in 0..count {
                    let dac = self.verb(pin, 0xf0200 | i)? as u8;
                    if !nodes.contains(&dac) {
                        continue;
                    }
                    let caps = self.verb(dac, 0xf0009)?;
                    if (caps >> 20) & 15 != 0 || caps & 1 == 0 {
                        continue;
                    }
                    if caps & (1 << 10) != 0 {
                        self.verb(dac, 0x70500)?;
                    }
                    if wcaps & (1 << 10) != 0 {
                        self.verb(pin, 0x70500)?;
                    }
                    if count > 1 {
                        self.verb(pin, 0x70100 | i)?;
                    }
                    self.verb(dac, 0x70610)?;
                    self.verb(dac, 0x20000 | u32::from(FORMAT))?;
                    self.verb(pin, 0x70740)?;
                    for (nid, flags) in [(pin, wcaps), (dac, caps)] {
                        if flags & 4 != 0 {
                            let amp =
                                self.verb(if flags & 8 != 0 { nid } else { group }, 0xf0012)?;
                            self.verb(nid, 0x3b000 | (amp & 127))?;
                        }
                    }
                    return Some((dac, pin));
                }
            }
        }
        None
    }
    unsafe fn halt(&mut self) -> Option<()> {
        self.stop_ms = 0;
        self.stream_write = None;
        put(self.stream, 0u8);
        wait(|| get::<u8>(self.stream) & 2 == 0)
    }
    unsafe fn play(&mut self, hz: u32, ms: u32, wave: u8, data: Option<&[u8]>) -> Option<()> {
        self.halt()?;
        let s = self.stream;
        put(s, 1u8);
        wait(|| get::<u8>(s) & 1 != 0)?;
        put(s, 0u8);
        wait(|| get::<u8>(s) & 1 == 0)?;
        let count = data.map_or(RATE * ms as usize / 1000, |bytes| bytes.len() / 4);
        let pcm =
            core::slice::from_raw_parts_mut(phys_to_virt(self.pcm).cast::<i16>(), PCM_PAGES * 2048);
        pcm.fill(0);
        if let Some(bytes) = data {
            for (sample, pair) in pcm.iter_mut().zip(bytes.chunks_exact(2)) {
                *sample = i16::from_le_bytes([pair[0], pair[1]]);
            }
        } else {
            let step = |hz| super::ac97::phase_step(hz, RATE as u32);
            super::ac97::write_stereo_chunk(
                pcm,
                count,
                wave,
                0,
                0,
                0,
                step(hz),
                step(hz * 5 / 4),
                step(hz * 3 / 2),
                true,
                true,
            );
        }
        let gains = self.gains();
        for (i, sample) in pcm[..count * 2].iter_mut().enumerate() {
            *sample = (i32::from(*sample) * gains[i % 2] / 10000) as i16;
        }
        let bdl = self.ring + 3072;
        let length = PCM_PAGES * 4096 / 2;
        for i in 0..2 {
            let entry = phys_to_virt(bdl).add(i * 16);
            write_volatile(entry.cast::<u64>(), self.pcm + (i * length) as u64);
            write_volatile(entry.add(8).cast::<u32>(), length as u32);
            write_volatile(entry.add(12).cast::<u32>(), 0);
        }
        put(s + 3, 0x1cu8);
        put(s + 2, 0x10u8);
        put(s + 8, (length * 2) as u32);
        put(s + 12, 1u16);
        put(s + 18, FORMAT);
        put(s + 24, bdl as u32);
        put(s + 28, 0u32);
        fence(Ordering::SeqCst);
        put(s, 2u8);
        wait(|| get::<u8>(s) & 2 != 0)?;
        self.stop_ms = pic_pit::uptime_ms() + ms as u64 + 30;
        Some(())
    }

    fn gains(&self) -> [i32; 2] {
        let balance = i32::from(self.balance);
        [
            (100 - balance.max(0)) * i32::from(self.level),
            (100 + balance.min(0)) * i32::from(self.level),
        ]
    }

    // SDnLPIB reports DMA progress in bytes. Keep at most one second of
    // audio in the 256 KiB ring, leaving a gap to distinguish an underrun.
    unsafe fn queued_frames(&self) -> usize {
        let Some(write) = self.stream_write else {
            return 0;
        };
        let ring = PCM_PAGES * 4096;
        let read = get::<u32>(self.stream + 4) as usize % ring;
        let frames = (write + ring - read) % ring / 4;
        if frames > RATE {
            0
        } else {
            frames
        }
    }

    unsafe fn stream_pcm(&mut self, bytes: &[u8]) -> Option<usize> {
        let queued = self.queued_frames();
        if bytes.is_empty() {
            return Some(queued);
        }
        let frames = queued + bytes.len() / 4;
        if frames > RATE {
            return None;
        }
        let ms = (frames * 1000).div_ceil(RATE) as u32;
        if queued == 0 {
            // Start (or recover from starvation) with a cleared ring.
            self.play(0, ms, 0, Some(bytes))?;
            self.stream_write = Some(bytes.len());
        } else {
            let gains = self.gains();
            let mut at = self.stream_write?;
            for (i, pair) in bytes.chunks_exact(2).enumerate() {
                let sample = i32::from(i16::from_le_bytes([pair[0], pair[1]]));
                let scaled = (sample * gains[i % 2] / 10000) as i16;
                write_volatile(phys_to_virt(self.pcm).add(at).cast::<i16>(), scaled);
                at = (at + 2) % (PCM_PAGES * 4096);
            }
            fence(Ordering::SeqCst);
            self.stream_write = Some(at);
            self.stop_ms = pic_pit::uptime_ms() + u64::from(ms) + 30;
        }
        Some(frames)
    }
}
pub fn init(devices: &[PciDevice]) -> bool {
    for dev in devices
        .iter()
        .filter(|d| d.class_code == 4 && d.subclass == 3 && d.vendor_id == 0x8086)
    {
        if let Some(dev) = unsafe { Hda::start(dev) } {
            *DEVICE.lock() = Some(dev);
            return true;
        }
    }
    false
}
// The desktop can be preempted by a process that immediately enters the
// audio syscall with interrupts masked. Never suspend a DEVICE lock holder.
// Keep discovery outside this helper: codec startup waits on timer ticks.
fn with_device<T>(f: impl FnOnce(&mut Hda) -> Option<T>) -> Option<T> {
    without_interrupts(|| {
        let mut device = DEVICE.lock();
        f(device.as_mut()?)
    })
}

pub fn present() -> bool {
    with_device(|_| Some(())).is_some()
}
pub fn play(hz: u32, ms: u32, wave: u8) -> bool {
    with_device(|d| unsafe { d.play(hz, ms, wave, None) }).is_some()
}
pub fn pcm(bytes: &[u8]) -> bool {
    if bytes.len() % 4 != 0 || bytes.is_empty() || bytes.len() > RATE * 4 {
        return false;
    }
    let ms = (bytes.len() * 1000).div_ceil(RATE * 4) as u32;
    with_device(|d| unsafe { d.play(0, ms, 0, Some(bytes)) }).is_some()
}
pub fn stream_pcm(bytes: &[u8]) -> Option<usize> {
    if bytes.len() % 4 != 0 || bytes.len() > RATE * 4 {
        return None;
    }
    with_device(|d| unsafe { d.stream_pcm(bytes) })
}
pub fn stop() {
    let _ = with_device(|d| unsafe { d.halt() });
}
pub fn poll() {
    let _ = with_device(|d| unsafe {
        if d.stop_ms != 0
            && (pic_pit::uptime_ms() >= d.stop_ms
                || (d.stream_write.is_some() && d.queued_frames() == 0))
        {
            d.halt()?;
        }
        Some(())
    });
}
pub fn set_output(level: u8, balance: i8) -> Option<u16> {
    with_device(|d| {
        d.level = level.min(100);
        d.balance = balance.clamp(-100, 100);
        Some(u16::from_le_bytes([d.level, d.balance as u8]))
    })
}

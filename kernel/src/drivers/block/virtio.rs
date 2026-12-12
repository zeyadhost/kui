//! PCI VirtIO block. Both the modern capability transport and transitional
//! legacy I/O transport feed the same split-ring implementation.
use super::*;
use crate::arch::port::{inb, inl, inw, outb, outl, outw};
const FLUSH: u32 = 1 << 9;
const RO: u32 = 1 << 5;
const PAGES: usize = 5;

fn r8(addr: u64) -> u8 {
    unsafe { ptr::read_volatile(addr as *const u8) }
}
fn w8(addr: u64, n: u8) {
    unsafe { ptr::write_volatile(addr as *mut u8, n) }
}
fn r16(addr: u64) -> u16 {
    unsafe { ptr::read_volatile(addr as *const u16) }
}
fn w16(addr: u64, n: u16) {
    unsafe { ptr::write_volatile(addr as *mut u16, n) }
}

enum Interface {
    Legacy(u16),
    Modern {
        common: u64,
        config: u64,
        notify: u64,
        multiplier: u32,
        span: u32,
    },
}
impl Interface {
    fn modern(dev: &PciDevice) -> Option<Self> {
        if dev.read32(4) & (1 << 20) == 0 {
            return None;
        }
        let mut pos = dev.read32(0x34) as u8;
        let mut regions = [0; 5];
        let (mut multiplier, mut span) = (0, 0);
        for _ in 0..48 {
            if pos < 0x40 || pos & 3 != 0 {
                break;
            }
            let header = dev.read32(pos);
            let off = pos;
            pos = (header >> 8) as u8;
            let kind = (header >> 24) as usize;
            if header as u8 != 9 || !matches!(kind, 1 | 2 | 4) {
                continue;
            }
            let min = if kind == 2 { 20 } else { 16 };
            if ((header >> 16) as u8) < min || off > 255 - (min - 1) {
                return None;
            }
            let idx = dev.read32(off + 4) as u8;
            if idx >= 6 {
                return None;
            }
            let bar = dev.read_bar(idx);
            if bar.base == 0 || bar.is_io {
                return None;
            }
            let offset = u64::from(dev.read32(off + 8));
            let size = dev.read32(off + 12);
            if size < [0, 56, 2, 0, 8][kind] || size > 65536 || offset & 3 != 0 {
                return None;
            }
            regions[kind] = paging::map_mmio(bar.base.checked_add(offset)?, size as usize);
            if kind == 2 {
                multiplier = dev.read32(off + 16);
                span = size;
            }
        }
        if regions[1] == 0 || regions[2] == 0 || regions[4] == 0 {
            return None;
        }
        Some(Self::Modern {
            common: regions[1],
            config: regions[4],
            notify: regions[2],
            multiplier,
            span,
        })
    }
    fn status(&self) -> u8 {
        match *self {
            Self::Legacy(port) => unsafe { inb(port + 18) },
            Self::Modern { common, .. } => r8(common + 20),
        }
    }
    fn set_status(&self, n: u8) {
        match *self {
            Self::Legacy(port) => unsafe { outb(port + 18, n) },
            Self::Modern { common, .. } => w8(common + 20, n),
        }
    }
    fn reset(&self) -> bool {
        self.set_status(0);
        poll(|| self.status() == 0)
    }
    fn negotiate(&self) -> Option<(u16, u64, u64, bool)> {
        self.set_status(1);
        self.set_status(3);
        let ro;
        let (q, capacity, notify) = match *self {
            Self::Legacy(p) => unsafe {
                let features = inl(p);
                ro = features & RO != 0;
                if !ro && features & FLUSH == 0 {
                    return None;
                }
                outl(p + 4, if ro { RO } else { FLUSH });
                outw(p + 14, 0);
                (
                    inw(p + 12),
                    u64::from(inl(p + 20)) | (u64::from(inl(p + 24)) << 32),
                    0,
                )
            },
            Self::Modern {
                common: c,
                config,
                notify,
                multiplier,
                span,
            } => {
                write32(c, 0);
                let features = read32(c + 4);
                write32(c, 1);
                ro = features & RO != 0;
                if !ro && features & FLUSH == 0 || read32(c + 4) & 1 == 0 {
                    return None;
                }
                write32(c + 8, 0);
                write32(c + 12, if ro { RO } else { FLUSH });
                write32(c + 8, 1);
                write32(c + 12, 1); // VIRTIO_F_VERSION_1
                self.set_status(11);
                if self.status() & 8 == 0 {
                    return None;
                }
                w16(c + 22, 0);
                let depth = r16(c + 24).min(256);
                w16(c + 24, depth);
                let noff = u32::from(r16(c + 30)).checked_mul(multiplier)?;
                if noff > span - 2 || noff & 1 != 0 {
                    return None;
                }
                let generation = r8(c + 21);
                let cap = u64::from(read32(config)) | (u64::from(read32(config + 4)) << 32);
                if generation != r8(c + 21) {
                    return None;
                }
                (depth, cap, notify + u64::from(noff))
            }
        };
        if !(4..=256).contains(&q) || !q.is_power_of_two() || capacity == 0 || (!ro && capacity < MIN_SECTORS) {
            return None;
        }
        Some((q, capacity, notify, ro))
    }
}

pub(super) struct Controller {
    interface: Interface,
    dma: Dma,
    available: u64,
    used: u64,
    notify: u64,
    index: u16,
    size: u16,
}
pub(super) fn probe(dev: &PciDevice, select_home: bool) -> Option<Disk> {
    if dev.vendor_id != 0x1af4 || !matches!(dev.device_id, 0x1001 | 0x1042) {
        return None;
    }
    dev.enable_bus_master_mmio();
    let interface = Interface::modern(dev).or_else(|| {
        let b = dev.read_bar(0);
        if dev.device_id != 0x1001 || !b.is_io || b.base == 0 || b.base > 0xffe0 {
            return None;
        }
        dev.enable_bus_master_io();
        Some(Interface::Legacy(b.base as u16))
    })?;
    if !interface.reset() {
        return None;
    }
    let Some((size, sectors, notify, ro)) = interface.negotiate() else {
        interface.reset();
        return None;
    };
    let dma = Dma::allocate(PAGES)?;
    let avail = dma.offset(size as usize * 16);
    let used = avail
        .offset(6 + 2 * size as usize)
        .0
        .next_multiple_of(PAGE as u64);
    w16(avail.addr(), 1); // no used-buffer interrupts
    match interface {
        Interface::Legacy(port) => unsafe { outl(port + 8, (dma.0 >> 12) as u32) },
        Interface::Modern { common: c, .. } => {
            split(c + 32, dma.0);
            split(c + 40, avail.0);
            split(c + 48, used);
            w16(c + 28, 1);
        }
    }
    interface.set_status(interface.status() | 4);
    let transport = Controller {
        interface,
        dma,
        available: avail.addr(),
        used: Dma(used).addr(),
        notify,
        index: 0,
        size,
    };
    let mut disk = Disk::new(sectors, Transport::Virtio(transport));
    if ro {
        if !crate::drivers::data::stage_iso(disk.sectors, |lba, b| disk.io(lba, Request::Read(b))) {
            fat::stage(&mut disk)
        }
    } else if select_home && disk.accepts() {
        return Some(disk);
    }
    if let Transport::Virtio(c) = disk.transport {
        if c.interface.reset() {
            unsafe { dma.release(PAGES) }
        }
    }
    None
}
impl Controller {
    pub(super) fn name(&self) -> &'static str {
        match self.interface {
            Interface::Modern { .. } => "virtio",
            Interface::Legacy(_) => "virtio-legacy",
        }
    }
    fn descriptor(&self, n: u64, buf: Dma, len: usize, flags: u16, next: u16) {
        let addr = self.dma.addr() + n * 16;
        split(addr, buf.0);
        write32(addr + 8, len as u32);
        w16(addr + 12, flags);
        w16(addr + 14, next);
    }
    pub(super) fn io(&mut self, lba: u64, req: Request<'_>) -> bool {
        let header = self.dma.offset(3 * PAGE);
        let status = header.offset(16);
        let data = self.dma.offset(4 * PAGE);
        let op = match req {
            Request::Read(_) => 0,
            Request::Write(_) => 1,
            Request::Flush => 4,
        };
        write32(header.addr(), op);
        split(header.addr() + 8, lba);
        w8(status.addr(), 0xff);
        self.descriptor(0, header, 16, 1, if op == 4 { 2 } else { 1 });
        if op != 4 {
            self.descriptor(1, data, req.len(), if op == 0 { 3 } else { 1 }, 2)
        }
        self.descriptor(2, status, 1, 2, 0);
        let slot = u64::from(self.index % self.size);
        w16(self.available + 4 + slot * 2, 0);
        req.prepare(data);
        self.index = self.index.wrapping_add(1);
        w16(self.available + 2, self.index);
        fence(Ordering::SeqCst);
        match self.interface {
            Interface::Legacy(port) => unsafe { outw(port + 16, 0) },
            Interface::Modern { .. } => w16(self.notify, 0),
        }
        if !poll(|| r16(self.used + 2) == self.index) {
            return false;
        }
        fence(Ordering::Acquire);
        let result = self.used + 4 + slot * 8;
        if read32(result) != 0
            || r8(status.addr()) != 0
            || (op == 0 && read32(result + 4) < req.len() as u32 + 1)
        {
            return false;
        }
        req.complete(data);
        true
    }
}

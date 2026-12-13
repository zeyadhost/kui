//! Polled RTL8139 legacy mode. A contiguous low DMA allocation holds
//! the 8 KiB receive ring, overflow space and four transmit buffers.
use super::pci::PciDevice;
use crate::{
    arch::port::{inb, inl, outb, outl, outw},
    mm::{phys_to_virt, pmm},
};
use core::{
    ptr,
    sync::atomic::{fence, Ordering},
};
use spin::Mutex;

const RING: usize = 8192;
const PAGES: usize = 5;
struct Card {
    io: u16,
    dma: u64,
    rx: usize,
    tx: usize,
}
static CARD: Mutex<Option<Card>> = Mutex::new(None);
pub fn init(devices: &[PciDevice]) -> Option<[u8; 6]> {
    let dev = devices
        .iter()
        .find(|p| (p.vendor_id, p.device_id, p.class_code) == (0x10ec, 0x8139, 2))?;
    let bar = dev.read_bar(0);
    if !bar.is_io || !(0x100..=0xff00).contains(&bar.base) {
        return None;
    }
    let io = bar.base as u16;
    dev.enable_bus_master_io();
    unsafe {
        outb(io + 0x52, 0);
        outb(io + 0x37, 0x10);
        (0..100000).find(|_| inb(io + 0x37) & 0x10 == 0)?;
        let mac = core::array::from_fn(|i| inb(io + i as u16));
        if mac == [0; 6] || mac[0] & 1 != 0 {
            return None;
        }
        let dma = pmm::alloc_dma32(PAGES)?;
        ptr::write_bytes(phys_to_virt(dma), 0, PAGES * 4096);
        outw(io + 0x3c, 0);
        outw(io + 0x3e, 0xffff);
        outl(io + 0x30, dma as u32);
        outb(io + 0x37, 0x0c);
        // Accept station and broadcast traffic. WRAP places the end of
        // a straddling frame in the reserved area immediately after RX.
        outl(io + 0x44, 0x0000_e78a);
        outl(io + 0x40, 0x0300_0600);
        *CARD.lock() = Some(Card {
            io,
            dma,
            rx: 0,
            tx: 0,
        });
        Some(mac)
    }
}
pub fn link_up() -> bool {
    CARD.lock()
        .as_ref()
        .is_some_and(|d| unsafe { inb(d.io + 0x58) & 4 == 0 })
}
pub fn send_frame(bytes: &[u8]) -> bool {
    if !(14..=1518).contains(&bytes.len()) {
        return false;
    }
    let mut guard = CARD.lock();
    let Some(d) = guard.as_mut() else {
        return false;
    };
    let offset = d.tx as u16 * 4;
    let phys = d.dma + 12288 + d.tx as u64 * 2048;
    unsafe {
        if inl(d.io + 0x10 + offset) & (1 << 13) == 0 {
            return false;
        }
        let data = phys_to_virt(phys);
        ptr::write_bytes(data, 0, 60);
        ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
        fence(Ordering::Release);
        outl(d.io + 0x20 + offset, phys as u32);
        outl(d.io + 0x10 + offset, bytes.len().max(60) as u32);
    }
    d.tx = (d.tx + 1) % 4;
    true
}
pub fn recv_frame(dst: &mut [u8]) -> Option<usize> {
    let mut guard = CARD.lock();
    let d = guard.as_mut()?;
    unsafe {
        if inb(d.io + 0x37) & 1 != 0 {
            return None;
        }
        let ptr = phys_to_virt(d.dma + d.rx as u64);
        let header = ptr::read_volatile(ptr.cast::<u32>());
        let len = (header >> 16) as usize;
        if len == 0xfff0 {
            return None;
        }
        fence(Ordering::Acquire);
        if !(4..=1522).contains(&len) {
            // A malformed header provides no safe next record boundary.
            outb(d.io + 0x37, 4);
            outl(d.io + 0x30, d.dma as u32);
            outb(d.io + 0x37, 12);
            outl(d.io + 0x44, 0xe78a);
            d.rx = 0;
            return None;
        }
        let data = (header & 1 != 0 && len >= 18 && len - 4 <= dst.len()).then(|| {
            ptr::copy_nonoverlapping(ptr.add(4), dst.as_mut_ptr(), len - 4);
            len - 4
        });
        d.rx = (d.rx + 4 + len).next_multiple_of(4) % RING;
        fence(Ordering::Release);
        outw(d.io + 0x38, (d.rx as u16).wrapping_sub(16));
        outw(d.io + 0x3e, 0xffff);
        data
    }
}

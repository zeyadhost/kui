//! Experimental polled PCH Ethernet, restricted to Meteor Lake I219-LM 18.
//! Bus mastering is the last step, after link negotiation and ring setup.
//! No IRQ handler is registered. IMC masks every cause, including link change.
mod control;
mod ring;
use super::pci::PciDevice;
use crate::{
    arch::gdt_idt::without_interrupts,
    mm::{paging, phys_to_virt, pmm},
};
use alloc::format;
use control::{Registers, Result, CTRL_EXT, IMC, RCTL, STATUS, TCTL};
use core::{
    arch::x86_64::{__cpuid, _rdtsc},
    ptr,
    sync::atomic::{fence, Ordering},
};
use ring::{Rx, Tx, COUNT, DD, RING_BYTES};
use spin::Mutex;

const RXQ: u32 = 0x2800;
const TXQ: u32 = 0x3800;
const HEAD: u32 = 0x10;
const TAIL: u32 = 0x18;
const DCTL: u32 = 0x28;
const DRIVER_LOADED: u32 = 1 << 28;
const ENABLE: u32 = 2;
const PCI_MEMORY: u32 = 2;
const PCI_MASTER: u32 = 4;

struct Mac {
    mmio: u64,
    ticks_per_us: u64,
}

impl Registers for Mac {
    fn read(&self, reg: u32) -> u32 {
        unsafe { ptr::read_volatile((self.mmio + u64::from(reg)) as *const u32) }
    }
    fn write(&self, reg: u32, value: u32) {
        unsafe { ptr::write_volatile((self.mmio + u64::from(reg)) as *mut u32, value) }
    }
    fn now_us(&self) -> u64 {
        (unsafe { _rdtsc() }) / self.ticks_per_us
    }
    fn delay_us(&self, us: u32) -> Result<()> {
        let start = unsafe { _rdtsc() };
        let ticks = self.ticks_per_us * u64::from(us);
        for _ in 0..us * 1000 {
            if unsafe { _rdtsc() }.wrapping_sub(start) >= ticks {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("TSC stalled")
    }
}

fn clock() -> Result<u64> {
    // CPUID.15H supplies the crystal and TSC ratio on Meteor Lake.
    let c = __cpuid(0x15);
    if c.eax == 0 {
        return Err("no TSC ratio");
    }
    let hz = u64::from(c.ecx) * u64::from(c.ebx) / u64::from(c.eax);
    if !(100_000_000..=10_000_000_000).contains(&hz) {
        return Err("invalid TSC rate");
    }
    Ok(hz.div_ceil(1_000_000))
}

struct Card {
    mac: Mac,
    dma: u64,
    rx: ring::Consumer,
    tx: ring::Producer,
}
static CARD: Mutex<Option<Card>> = Mutex::new(None);

impl Card {
    fn configure(&self, dev: &PciDevice) -> Result<()> {
        // DMA32 pages are initially zero. Page 0 holds both rings. All
        // descriptors stay CPU-owned until we publish tails and enable RX.
        for i in 0..COUNT {
            let slot = phys_to_virt(self.dma).cast::<Rx>();
            unsafe {
                slot.add(i).write_volatile(Rx {
                    addr: ring::buffer(self.dma, i, false),
                    ..Rx::default()
                });
            }
        }
        let m = &self.mac;
        m.write(IMC, u32::MAX);
        m.write(RCTL, 0);
        m.write(TCTL, 1 << 3);
        // RXCSUM: no offload
        m.write(0x5000, 0);
        // RFCTL: disable NFS filters and extended RX descriptors.
        m.write(0x5008, (m.checked(0x5008)? & !(1 << 15)) | 0xc0);
        for (queue, offset) in [(RXQ, 0), (TXQ, RING_BYTES)] {
            let base = self.dma as u32 + offset as u32;
            m.write(queue, base);
            m.write(queue + 4, 0);
            m.write(queue + 8, RING_BYTES as u32);
            m.write(queue + HEAD, 0);
            m.write(queue + TAIL, 0);
            if m.read(queue) != base
                || m.read(queue + 4) != 0
                || m.read(queue + 8) != RING_BYTES as u32
            {
                return Err("ring readback failed");
            }
        }
        // Descriptor granularity, single-descriptor writeback for polling.
        m.write(RXQ + DCTL, 0x0101_0108);
        let txdctl = (m.checked(TXQ + DCTL)? & !0x003f_3f3f) | 0x0141_001f;
        m.write(TXQ + DCTL, txdctl);
        m.write(TXQ + DCTL + 0x100, txdctl);
        // PCH transmit arbitration and copper inter-packet gap.
        m.write(0x3840, m.checked(0x3840)? | 0x0d80_0000);
        m.write(0x3940, m.checked(0x3940)? | 0x5500_0000);
        m.write(0x410, 8 | (8 << 10) | (6 << 20));
        let ext = m.checked(CTRL_EXT)?;
        fence(Ordering::SeqCst);
        let command = dev.read32(4) & 0xffff;
        if command & (PCI_MASTER | PCI_MEMORY) != PCI_MEMORY {
            return Err("PCI command changed");
        }
        dev.enable_bus_master_mmio();
        if dev.read32(4) & 0xffff != (command | PCI_MASTER) {
            return Err("bus mastering rejected");
        }
        m.write(CTRL_EXT, ext | DRIVER_LOADED);
        m.write(RXQ + TAIL, (COUNT - 1) as u32);
        m.write(TCTL, ENABLE | (1 << 3) | (15 << 4) | (63 << 12) | (1 << 24)); // pad short frames
        m.write(RCTL, ENABLE | (1 << 15) | (1 << 26)); // broadcast, strip FCS, 2 KiB
        m.read(STATUS);
        Ok(())
    }

    fn send(&mut self, frame: &[u8]) -> bool {
        let tx = phys_to_virt(self.dma + RING_BYTES as u64).cast::<Tx>();
        let addr = ring::buffer(self.dma, self.tx.tail, true);
        let Some(desc) = Tx::packet(addr, frame.len()) else {
            return false;
        };
        let Some(index) = self
            .tx
            .reserve(|i| unsafe { ptr::addr_of!((*tx.add(i)).status).read_volatile() & DD != 0 })
        else {
            return false;
        };
        fence(Ordering::Acquire);
        unsafe {
            ptr::copy_nonoverlapping(frame.as_ptr(), phys_to_virt(addr), frame.len());
            tx.add(index).write_volatile(desc);
        }
        fence(Ordering::Release);
        self.mac.write(TXQ + TAIL, self.tx.tail as u32);
        true
    }

    fn receive(&mut self, dst: &mut [u8]) -> Option<usize> {
        for _ in 0..COUNT {
            let i = self.rx.head;
            let slot = phys_to_virt(self.dma).cast::<Rx>().wrapping_add(i);
            let addr = ring::buffer(self.dma, i, false);
            let len = unsafe {
                if ptr::addr_of!((*slot).status).read_volatile() & DD == 0 {
                    return None;
                }
                fence(Ordering::Acquire);
                let len = self.rx.consume(slot.read_volatile(), dst.len());
                if let Some(n) = len {
                    ptr::copy_nonoverlapping(phys_to_virt(addr), dst.as_mut_ptr(), n);
                }
                slot.write_volatile(Rx {
                    addr,
                    ..Rx::default()
                });
                len
            };
            fence(Ordering::Release);
            self.mac.write(RXQ + TAIL, i as u32);
            if len.is_some() {
                return len;
            }
        }
        None
    }
}

fn start(dev: &PciDevice, report: &mut dyn FnMut(&str)) -> Result<[u8; 6]> {
    let bar = dev.read_bar(0);
    if bar.is_io || bar.base == 0 || bar.base > 0xfffe_0000 || bar.base & 0x1ffff != 0 {
        return Err("invalid BAR0");
    }
    let ticks_per_us = clock()?;
    let mmio = paging::try_map_mmio(bar.base, 128 * 1024).ok_or("BAR0 mapping failed")?;
    let mac = Mac { mmio, ticks_per_us };
    // Fixed PM capability on 550a. Do not acknowledge write-one-to-clear PME.
    if dev.read32(0xc8) & 0xff == 1 && dev.read32(0xcc) & 3 != 0 {
        dev.write32(0xcc, dev.read32(0xcc) & 0x7ffc);
        mac.delay_us(20_000)?;
        if dev.read32(0xcc) & 3 != 0 {
            return Err("D0 transition failed");
        }
    }
    let command = dev.read32(4) & 0xffff;
    dev.write32(4, (command | PCI_MEMORY) & !PCI_MASTER);
    if dev.read32(4) & 6 != PCI_MEMORY {
        return Err("PCI memory enable failed");
    }
    let addr = mac.reset()?;
    report(&format!(
        "i219: MAC {}  PHY autonegotiating",
        crate::net::format_mac(addr)
    ));
    let (speed, duplex) = mac.negotiate()?;
    let dma = pmm::alloc_dma32(ring::DMA_PAGES).ok_or("no DMA32 memory")?;
    let card = Card {
        mac,
        dma,
        rx: Default::default(),
        tx: Default::default(),
    };
    if let Err(reason) = card.configure(dev) {
        // All fallible setup precedes enabling the queues.
        pmm::free_contiguous(dma, ring::DMA_PAGES);
        return Err(reason);
    }
    *CARD.lock() = Some(card);
    report(&format!("i219: link up {speed} Mb/s {duplex} duplex"));
    Ok(addr)
}

// Negotiation can fail before CARD is installed. Preserve the probe
// outcome so a disconnected Latitude does not look like a missing NIC.
static FAILURE: spin::Once<&'static str> = spin::Once::new();

pub fn probe_failure() -> Option<&'static str> {
    FAILURE.get().copied()
}
pub use control::NO_LINK;

pub fn init(devices: &[PciDevice], report: &mut dyn FnMut(&str)) -> Option<[u8; 6]> {
    for dev in devices {
        if (dev.vendor_id, dev.class_code, dev.subclass) != (0x8086, 2, 0) {
            continue;
        }
        match dev.device_id {
            0x550a => {}
            0x550b..=0x5511 => {
                report(&format!(
                    "i219: 8086:{:04x} unsupported, skipped",
                    dev.device_id
                ));
                continue;
            }
            _ => continue,
        }
        report(&format!(
            "i219: probing 8086:550a at {:02x}:{:02x}.{}",
            dev.bus, dev.slot, dev.func
        ));
        let original = dev.read32(4) & 0xffff;
        return match start(dev, report) {
            Ok(addr) => Some(addr),
            Err(reason) => {
                FAILURE.call_once(|| reason);
                // Never reactivate firmware DMA after a failed reset.
                dev.write32(4, original & !PCI_MASTER);
                report(&format!("i219: {reason}, continuing offline"));
                None
            }
        };
    }
    None
}

pub fn send_frame(frame: &[u8]) -> bool {
    without_interrupts(|| CARD.lock().as_mut().is_some_and(|c| c.send(frame)))
}
pub fn recv_frame(dst: &mut [u8]) -> Option<usize> {
    without_interrupts(|| CARD.lock().as_mut()?.receive(dst))
}
pub fn link_up() -> bool {
    without_interrupts(|| {
        CARD.lock()
            .as_ref()
            .is_some_and(|c| ring::link(c.mac.read(STATUS)).is_some())
    })
}

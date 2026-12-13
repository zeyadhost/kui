//! VirtIO 1.x PCI network device. Split RX/TX queues, no offloading or
//! interrupt delivery. RX buffers stay leased to the device until returned.
use super::pci::PciDevice;
use crate::{
    arch::gdt_idt::without_interrupts,
    mm::{paging, phys_to_virt, pmm},
};
use core::{
    ptr::{read_volatile, write_volatile},
    sync::atomic::{fence, Ordering},
};
use spin::Mutex;

const N: usize = 32;
const STRIDE: usize = 2048;
const HEADER: usize = 12;
const MAC: u32 = 1 << 5;
const STATUS: u32 = 1 << 16;
const AVAIL: usize = N * 16;
const USED: usize = 1024;
const REGION: usize = 1 + N * STRIDE / 4096;
static DEVICE: Mutex<Option<Adapter>> = Mutex::new(None);

unsafe fn get<T>(addr: u64) -> T {
    read_volatile(addr as *const T)
}
unsafe fn put<T>(addr: u64, value: T) {
    write_volatile(addr as *mut T, value)
}

struct Caps {
    common: u64,
    notify: u64,
    mult: u32,
    notify_len: u32,
    device: u64,
}
impl Caps {
    fn find(pci: &PciDevice) -> Option<Self> {
        if pci.read32(4) & (1 << 20) == 0 {
            return None;
        }
        let mut caps = Self {
            common: 0,
            notify: 0,
            mult: 0,
            notify_len: 0,
            device: 0,
        };
        let mut at = (pci.read32(0x34) & 0xfc) as u8;
        for _ in 0..48 {
            if at < 0x40 {
                break;
            }
            let header = pci.read32(at);
            let kind = header >> 24;
            if header as u8 == 9 && matches!(kind, 1 | 2 | 4) {
                if at > 0xf0 || ((header >> 16) & 255) < 16 {
                    return None;
                }
                let bar = pci.read32(at + 4) as u8;
                if bar > 5 {
                    return None;
                }
                let bar = pci.read_bar(bar);
                let off = pci.read32(at + 8);
                let length = pci.read32(at + 12);
                let base = bar.base.checked_add(off as u64)?;
                if bar.is_io || bar.base == 0 || base & 3 != 0 || length > 1 << 20 {
                    return None;
                }
                match kind {
                    1 if length >= 56 => caps.common = paging::map_mmio(base, 56),
                    2 if length >= 2 && at <= 0xec && (header >> 16) as u8 >= 20 => {
                        caps.notify = paging::map_mmio(base, length as usize);
                        caps.mult = pci.read32(at + 16);
                        caps.notify_len = length;
                    }
                    4 if length >= 8 => caps.device = paging::map_mmio(base, 8),
                    _ => return None,
                }
            }
            at = (header >> 8) as u8 & !3;
        }
        (caps.common != 0 && caps.notify != 0 && caps.device != 0).then_some(caps)
    }
}

struct Ring {
    base: u64,
    phys: u64,
    notify: u64,
    head: u16,
    tail: u16,
    number: u16,
}
impl Ring {
    unsafe fn new(c: &Caps, number: u16, phys: u64) -> Option<Self> {
        let m = c.common;
        put(m + 22, number);
        if get::<u16>(m + 24) < N as u16 || get::<u16>(m + 28) != 0 {
            return None;
        }
        let offset = u32::from(get::<u16>(m + 30)).checked_mul(c.mult)?;
        if offset & 1 != 0 || offset > c.notify_len - 2 {
            return None;
        }
        let base = phys_to_virt(phys) as u64;
        put(base + AVAIL as u64, 1u16); // VRING_AVAIL_F_NO_INTERRUPT
        put(m + 24, N as u16);
        for (reg, offset) in [(32, 0), (40, AVAIL), (48, USED)] {
            let p = phys + offset as u64;
            put(m + reg, p as u32);
            put(m + reg + 4, (p >> 32) as u32);
        }
        fence(Ordering::SeqCst);
        put(m + 28, 1u16);
        Some(Self {
            base,
            phys,
            notify: c.notify + offset as u64,
            head: 0,
            tail: 0,
            number,
        })
    }
    unsafe fn submit(&mut self, index: usize, len: usize) {
        let entry = self.base + (index * 16) as u64;
        put(entry, self.phys + 4096 + (index * STRIDE) as u64);
        put(entry + 8, len as u32);
        put(entry + 12, if self.number == 0 { 2u16 } else { 0u16 });
        let avail = self.base + AVAIL as u64;
        put(
            avail + 4 + 2 * (self.head as usize % N) as u64,
            index as u16,
        );
        fence(Ordering::Release);
        self.head = self.head.wrapping_add(1);
        put(avail + 2, self.head);
    }
    unsafe fn kick(&self) {
        fence(Ordering::SeqCst);
        put(self.notify, self.number);
    }
    unsafe fn pop(&mut self) -> Option<(usize, usize)> {
        let used = self.base + USED as u64;
        if get::<u16>(used + 2) == self.tail {
            return None;
        }
        fence(Ordering::Acquire);
        let item = used + 4 + 8 * (self.tail as usize % N) as u64;
        self.tail = self.tail.wrapping_add(1);
        let id = get::<u32>(item) as usize;
        (id < N).then(|| (id, get::<u32>(item + 4) as usize))
    }
    fn payload(&self, id: usize) -> *mut u8 {
        (self.base + 4096 + (id * STRIDE + HEADER) as u64) as *mut u8
    }
}
struct Adapter {
    rx: Ring,
    tx: Ring,
    available: u32,
    link: u64,
}
pub fn init(devices: &[PciDevice]) -> Option<[u8; 6]> {
    let pci = devices
        .iter()
        .find(|p| p.vendor_id == 0x1af4 && matches!(p.device_id, 0x1000 | 0x1041))?;
    pci.enable_bus_master_mmio();
    let c = Caps::find(pci)?;
    unsafe {
        let m = c.common;
        put(m + 20, 0u8);
        for _ in 0..100_000 {
            if get::<u8>(m + 20) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        if get::<u8>(m + 20) != 0 {
            return None;
        }
        put(m + 20, 1u8);
        put(m + 20, 3u8);
        put(m, 1u32);
        if get::<u32>(m + 4) & 1 == 0 {
            return None;
        }
        put(m, 0u32);
        let features = get::<u32>(m + 4) & (MAC | STATUS);
        if features & MAC == 0 {
            return None;
        }
        put(m + 8, 0u32);
        put(m + 12, features);
        put(m + 8, 1u32);
        put(m + 12, 1u32);
        put(m + 20, 11u8);
        if get::<u8>(m + 20) & 8 == 0 || get::<u16>(m + 18) < 2 {
            return None;
        }
        let mac = core::array::from_fn(|i| get::<u8>(c.device + i as u64));
        let phys = pmm::alloc_contiguous(2 * REGION)?;
        let Some((mut rx, tx)) =
            Ring::new(&c, 0, phys).zip(Ring::new(&c, 1, phys + (REGION * 4096) as u64))
        else {
            put(m + 20, 0u8);
            // Reclaim only after the device acknowledges the queue reset.
            if get::<u8>(m + 20) == 0 {
                pmm::free_contiguous(phys, 2 * REGION)
            }
            return None;
        };
        for i in 0..N {
            rx.submit(i, STRIDE)
        }
        put(m + 20, 15u8);
        rx.kick();
        let link = if features & STATUS != 0 {
            c.device + 6
        } else {
            0
        };
        *DEVICE.lock() = Some(Adapter {
            rx,
            tx,
            link,
            available: u32::MAX,
        });
        Some(mac)
    }
}

pub fn link_up() -> bool {
    without_interrupts(|| {
        DEVICE
            .lock()
            .as_ref()
            .is_some_and(|d| d.link == 0 || unsafe { get::<u16>(d.link) & 1 != 0 })
    })
}
pub fn send_frame(frame: &[u8]) -> bool {
    if !(14..=STRIDE - HEADER).contains(&frame.len()) {
        return false;
    }
    without_interrupts(|| unsafe {
        let mut guard = DEVICE.lock();
        let Some(d) = guard.as_mut() else {
            return false;
        };
        for _ in 0..N {
            let Some((id, _)) = d.tx.pop() else { break };
            d.available |= 1 << id;
        }
        let id = d.available.trailing_zeros() as usize;
        if id >= N {
            return false;
        }
        d.available &= !(1 << id);
        let dest = d.tx.payload(id);
        dest.sub(HEADER).write_bytes(0, HEADER);
        dest.copy_from_nonoverlapping(frame.as_ptr(), frame.len());
        d.tx.submit(id, frame.len() + HEADER);
        d.tx.kick();
        true
    })
}
pub fn recv_frame(dst: &mut [u8]) -> Option<usize> {
    without_interrupts(|| unsafe {
        let mut guard = DEVICE.lock();
        let rx = &mut guard.as_mut()?.rx;
        let (id, len) = rx.pop()?;
        let result = ((HEADER + 14..=STRIDE).contains(&len) && len - HEADER <= dst.len())
            .then(|| {
                core::ptr::copy_nonoverlapping(rx.payload(id), dst.as_mut_ptr(), len - HEADER);
                len - HEADER
            });
        rx.submit(id, STRIDE);
        rx.kick();
        result
    })
}

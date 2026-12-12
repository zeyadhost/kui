//! QEMU Standard VGA / Bochs DISPI scanout. Retain the firmware's mode and
//! mappings, and reserve the following video-memory page only if it fits.
use super::pci::PciDevice;
use crate::arch::port::{inw, outw};
use crate::mm::{hhdm_offset, paging};
use core::sync::atomic::{AtomicBool, Ordering};

static ACTIVE: AtomicBool = AtomicBool::new(false);

fn reg(index: u16) -> u16 {
    unsafe {
        outw(0x1ce, index);
        inw(0x1cf)
    }
}
pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

pub fn init(
    devices: &[PciDevice],
    framebuffer: *mut u32,
    width: usize,
    height: usize,
    pitch: usize,
) -> Option<*mut u32> {
    let dev = devices
        .iter()
        .find(|p| (p.vendor_id, p.device_id, p.class_code) == (0x1234, 0x1111, 3))?;
    let bar = dev.read_bar(0);
    if bar.is_io
        || bar.base == 0
        || bar.base + hhdm_offset() != framebuffer as u64
        || !(0xb0c4..=0xb0c5).contains(&reg(0))
        || reg(4) & 0x41 != 0x41
        || reg(1) as usize != width
        || reg(2) as usize != height
        || reg(3) != 32
        || reg(6) as usize != pitch
        || reg(8) != 0
        || reg(9) != 0
    {
        return None;
    }
    let bytes = pitch.checked_mul(height)?.checked_mul(4)?;
    if bytes % 4096 != 0 || bytes * 2 > reg(10) as usize * 65536 || height * 2 > reg(7) as usize {
        return None;
    }
    let next = paging::map_mmio(bar.base + bytes as u64, bytes);
    ACTIVE.store(true, Ordering::Release);
    crate::serial_println!(
        "[video] Bochs DISPI {}x{} hardware page flips",
        width,
        height
    );
    Some(next as *mut u32)
}
pub fn select(y: u16) {
    unsafe {
        core::arch::asm!("sfence", options(nostack));
        outw(0x1ce, 9);
        outw(0x1cf, y);
    }
}

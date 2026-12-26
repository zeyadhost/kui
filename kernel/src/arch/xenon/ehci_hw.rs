//! XeLL sets up both EHCI PCI functions before handing over the console.
//! Use the initialized BARs only. The CPU's SoC window is not a DMA address.
use super::{
    ehci::{self, Bus, DMA_BYTES},
    ohci::pci_mmio,
    timebase,
};
use alloc::{format, string::String, vec::Vec};
use core::{arch::asm, ptr};

#[repr(align(4096))]
struct Page([u8; DMA_BYTES]);

// Kept for the lifetime of the kernel, including a failed schedule halt.
static mut PAGES: [Page; 2] = [Page([0; DMA_BYTES]), Page([0; DMA_BYTES])];

struct Xenon {
    regs: usize,
    page: *mut u8,
}

fn read32(reg: usize) -> u32 {
    unsafe {
        let value = ptr::read_volatile(reg as *const u32);
        asm!("eieio", options(nostack));
        u32::from_le(value)
    }
}

impl Xenon {
    fn flush(&self) {
        unsafe {
            asm!("sync", options(nostack));
            for off in (0..DMA_BYTES).step_by(128) {
                asm!("dcbf 0, {0}", in(reg) self.page.add(off), options(nostack));
            }
            asm!("sync", options(nostack));
        }
    }
}

impl Bus for Xenon {
    fn read(&mut self, off: usize) -> u32 {
        read32(self.regs + off)
    }

    fn write(&mut self, off: usize, v: u32) {
        unsafe {
            ptr::write_volatile((self.regs + off) as *mut u32, v.to_le());
            asm!("sync", options(nostack));
        }
    }

    fn delay(ms: u64) {
        if !timebase::is_running() {
            timebase::delay_ms(ms);
            return;
        }
        let then = timebase::now();
        let ticks = (timebase::DEFAULT_TIMEBASE_HZ / 1000) * ms;
        // Keep a finite fallback even if the timebase stops mid-probe.
        for _ in 0..ms * 100_000 {
            if timebase::now().wrapping_sub(then) >= ticks {
                break;
            }
            core::hint::spin_loop();
        }
    }

    fn dma(&self) -> u32 {
        self.page as usize as u32
    }

    fn publish(&mut self, bytes: &[u8; DMA_BYTES]) {
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), self.page, DMA_BYTES);
        }
        self.flush();
    }

    fn collect(&mut self, bytes: &mut [u8; DMA_BYTES]) {
        self.flush();
        unsafe {
            ptr::copy_nonoverlapping(self.page, bytes.as_mut_ptr(), DMA_BYTES);
        }
    }
}

/// Called once on the primary hardware thread, before OHCI starts.
/// Each function keeps its own queue page even if it fails to stop.
pub fn inventory() -> Vec<String> {
    let mut lines = Vec::new();
    for (i, (cfg, expected_id, expected_bar)) in [
        (0xd012_1000, 0x5805_1414, 0xea00_3000),
        (0xd012_9000, 0x5807_1414, 0xea00_5000),
    ]
    .into_iter()
    .enumerate()
    {
        let cfg = pci_mmio(cfg);
        let id = read32(cfg);
        let bar = read32(cfg + 0x10) & !15;
        let command = read32(cfg + 4) & 0xffff;
        if id != expected_id || bar != expected_bar || command & 6 != 6 {
            lines.push(format!(
                "ehci{i}: PCI {id:08x} BAR={bar:08x} cmd={command:04x}, skipped"
            ));
            continue;
        }
        let page = unsafe { ptr::addr_of_mut!(PAGES[i].0).cast::<u8>() };
        let mut bus = Xenon {
            regs: pci_mmio(bar as usize),
            page,
        };
        ehci::probe(&mut bus, i, &mut lines);
    }
    lines
}

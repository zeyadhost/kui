//! ACPI MADT routing for the legacy IRQs used by kui. All I/O APIC window
//! accesses happen on the BSP during boot with interrupts masked.
use super::lapic;
use crate::mm::paging;
use core::ptr::{read_volatile, write_volatile};

const MASKED: u32 = 1 << 16;
const IRQS: [u8; 5] = [0, 1, 3, 4, 12];

#[derive(Clone, Copy)]
struct Pin {
    base: u64,
    reg: u8,
    config: u32,
}

#[derive(Clone, Copy)]
pub(super) struct Routes([Pin; IRQS.len()]);

fn read(base: u64, reg: u8) -> u32 {
    unsafe {
        write_volatile(base as *mut u32, u32::from(reg));
        read_volatile((base + 16) as *const u32)
    }
}

fn write(base: u64, reg: u8, value: u32) {
    unsafe {
        write_volatile(base as *mut u32, u32::from(reg));
        write_volatile((base + 16) as *mut u32, value);
    }
}

fn word(entry: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        entry.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

impl Routes {
    pub(super) fn discover(madt: &[u8]) -> Option<Self> {
        let mut source = IRQS.map(|irq| (u32::from(irq), 0));
        let mut entries = madt.get(44..)?;
        while !entries.is_empty() {
            let length = usize::from(*entries.get(1)?);
            if length < 2 || length > entries.len() {
                return None;
            }
            let (entry, rest) = entries.split_at(length);
            entries = rest;
            if entry[0] != 2 || *entry.get(2)? != 0 {
                continue;
            }
            let Some(index) = IRQS.iter().position(|irq| Some(irq) == entry.get(3)) else {
                continue;
            };
            let flags = *entry.get(8)?;
            if flags & 3 == 2 || flags & 12 == 8 {
                return None;
            }
            let polarity = if flags & 3 == 3 { 1 << 13 } else { 0 };
            let trigger = if flags & 12 == 12 { 1 << 15 } else { 0 };
            source[index] = (word(entry, 4)?, polarity | trigger);
        }

        let mut pins = [Pin {
            base: 0,
            reg: 0,
            config: 0,
        }; IRQS.len()];
        let mut entries = madt.get(44..)?;
        while !entries.is_empty() {
            // First pass validated the variable-length entry boundaries.
            let (entry, rest) = entries.split_at(usize::from(entries[1]));
            entries = rest;
            if entry[0] != 1 {
                continue;
            }
            let phys = word(entry, 4)?;
            if phys == 0 || phys & 4095 != 0 {
                return None;
            }
            let first = word(entry, 8)?;
            let base = paging::map_mmio(u64::from(phys), 4096);
            let last = (read(base, 1) >> 16) & 255;
            if last > 119 {
                return None;
            }
            for (i, &(gsi, flags)) in source.iter().enumerate() {
                if let Some(offset) = gsi.checked_sub(first).filter(|offset| *offset <= last) {
                    if pins[i].base != 0 || source[..i].iter().any(|(other, _)| *other == gsi) {
                        return None;
                    }
                    pins[i] = Pin {
                        base,
                        reg: 0x10 + 2 * offset as u8,
                        config: flags | u32::from(32 + IRQS[i]),
                    };
                }
            }
        }
        pins.iter().all(|pin| pin.base != 0).then_some(Self(pins))
    }

    pub(super) fn enable(self, destination: u8) {
        for pin in self.0 {
            write(pin.base, pin.reg, MASKED);
            write(pin.base, pin.reg + 1, u32::from(destination) << 24);
            write(pin.base, pin.reg, pin.config);
        }
    }

    pub(super) fn disable(self) {
        for pin in self.0 {
            write(pin.base, pin.reg, MASKED);
        }
        lapic::eoi();
    }
}

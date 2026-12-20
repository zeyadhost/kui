use alloc::vec::Vec;

use crate::arch::port::{inl, outl};

// CF8 selects the target for the following CFC access on every CPU.
// Lock one pair at a time, never a device's reset wait or a polling loop.
static CONFIG: spin::Mutex<()> = spin::Mutex::new(());

const PCI_CONFIG_ADDR: u16 = 0xCF8;
const PCI_CONFIG_DATA: u16 = 0xCFC;

#[derive(Debug, Clone, Copy)]
pub struct PciBar {
    pub base: u64,
    pub is_io: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct PciDevice {
    pub bus: u8,
    pub slot: u8,
    pub func: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class_code: u8,
    pub subclass: u8,
    pub prog_if: u8,
    pub irq_line: u8,
}

impl PciDevice {
    pub fn vendor_name(&self) -> &'static str {
        match self.vendor_id {
            0x8086 => "Intel",
            0x1234 => "QEMU/Bochs",
            0x1AF4 => "RedHat/VirtIO",
            0x1B36 => "QEMU",
            0x10DE => "NVIDIA",
            0x1002 => "AMD",
            _ => "PCI",
        }
    }

    pub fn class_name(&self) -> &'static str {
        match (self.class_code, self.subclass, self.prog_if) {
            (0x00, _, _) => "Unclassified",
            (0x01, 0x01, _) => "IDE Storage",
            (0x01, 0x06, _) => "SATA AHCI",
            (0x01, 0x08, 0x02) => "NVMe",
            (0x01, _, _)
                if self.vendor_id == 0x1af4 && matches!(self.device_id, 0x1001 | 0x1042) =>
            {
                "VirtIO block"
            }
            (0x01, _, _) => "Mass Storage",
            (0x02, 0x00, _) => "Ethernet NIC",
            (0x02, _, _) => "Network",
            (0x03, 0x00, _) => "VGA Display",
            (0x03, _, _) => "Display",
            (0x04, 0x01, _) => "AC97 Audio",
            (0x04, 0x03, _) => "HD Audio",
            (0x04, _, _) => "Multimedia",
            (0x06, 0x00, _) => "Host Bridge",
            (0x06, 0x01, _) => "ISA Bridge",
            (0x06, 0x04, _) => "PCI Bridge",
            (0x06, 0x80, _) => "Bridge",
            (0x06, _, _) => "System Bridge",
            (0x0C, 0x03, 0x30) => "USB xHCI",
            (0x0C, 0x03, _) => "USB Host",
            (0x0C, 0x05, _) => "SMBus",
            _ => "Device",
        }
    }

    pub fn read32(&self, offset: u8) -> u32 {
        pci_read32(self.bus, self.slot, self.func, offset)
    }

    pub fn write32(&self, offset: u8, val: u32) {
        pci_write32(self.bus, self.slot, self.func, offset, val);
    }

    pub fn enable_bus_master_mmio(&self) {
        let cmd = self.read32(0x04) & 0xffff; // avoid clearing W1C status bits
                                              // Bit 1 = Memory Space Enable, Bit 2 = Bus Master Enable
        self.write32(0x04, cmd | 0x0006);
    }

    pub fn enable_bus_master_io(&self) {
        let cmd = self.read32(0x04) & 0xffff; // avoid clearing W1C status bits
                                              // Bit 0 = I/O Space Enable, Bit 2 = Bus Master Enable
        self.write32(0x04, cmd | 0x0005);
    }

    pub fn read_bar(&self, bar_index: u8) -> PciBar {
        let offset = 0x10 + bar_index * 4;
        let low = self.read32(offset);
        if (low & 0x01) != 0 {
            PciBar {
                base: (low & 0xFFFF_FFFC) as u64,
                is_io: true,
            }
        } else {
            let mem_type = (low >> 1) & 0x03;
            let base_low = (low & 0xFFFF_FFF0) as u64;
            let base = if mem_type == 0x02 && bar_index < 5 {
                let high = self.read32(offset + 4) as u64;
                (high << 32) | base_low
            } else {
                base_low
            };
            PciBar { base, is_io: false }
        }
    }
}

pub fn pci_read32(bus: u8, slot: u8, func: u8, offset: u8) -> u32 {
    let addr: u32 = 0x8000_0000
        | ((bus as u32) << 16)
        | ((slot as u32) << 11)
        | ((func as u32) << 8)
        | ((offset as u32) & 0xFC);
    crate::arch::gdt_idt::without_interrupts(|| {
        let _guard = CONFIG.lock();
        unsafe {
            outl(PCI_CONFIG_ADDR, addr);
            inl(PCI_CONFIG_DATA)
        }
    })
}

pub fn pci_write32(bus: u8, slot: u8, func: u8, offset: u8, val: u32) {
    let addr: u32 = 0x8000_0000
        | ((bus as u32) << 16)
        | ((slot as u32) << 11)
        | ((func as u32) << 8)
        | ((offset as u32) & 0xFC);
    crate::arch::gdt_idt::without_interrupts(|| {
        let _guard = CONFIG.lock();
        unsafe {
            outl(PCI_CONFIG_ADDR, addr);
            outl(PCI_CONFIG_DATA, val);
        }
    })
}

/// Follow configured PCI-to-PCI bridges, once per secondary bus. Devices on
/// bus zero retain their existing enumeration order. Firmware is responsible
/// for assigning bus numbers and BARs before the kernel takes over.
pub fn scan_all() -> Vec<PciDevice> {
    let mut seen = [false; 256];
    seen[0] = true;
    let mut devices = Vec::new();
    scan_bus(0, &mut devices);
    let mut index = 0;
    while index < devices.len() {
        let bridge = &devices[index];
        index += 1;
        if (bridge.class_code, bridge.subclass) != (6, 4) {
            continue;
        }
        let numbers = bridge.read32(0x18);
        let bus = (numbers >> 8) as u8;
        let limit = (numbers >> 16) as u8;
        if bus > limit || seen[usize::from(bus)] {
            continue;
        }
        seen[usize::from(bus)] = true;
        scan_bus(bus, &mut devices);
    }
    devices
}
fn scan_bus(bus: u8, devices: &mut Vec<PciDevice>) {
    for slot in 0..32u8 {
        for func in 0..8u8 {
            let id = pci_read32(bus, slot, func, 0x00);
            let vendor_id = (id & 0xFFFF) as u16;
            if vendor_id == 0xFFFF {
                if func == 0 {
                    break;
                }
                continue;
            }
            let device_id = ((id >> 16) & 0xFFFF) as u16;
            let class_reg = pci_read32(bus, slot, func, 0x08);
            let class_code = ((class_reg >> 24) & 0xFF) as u8;
            let subclass = ((class_reg >> 16) & 0xFF) as u8;
            let prog_if = ((class_reg >> 8) & 0xFF) as u8;
            let irq_reg = pci_read32(bus, slot, func, 0x3C);
            let irq_line = (irq_reg & 0xFF) as u8;
            devices.push(PciDevice {
                bus,
                slot,
                func,
                vendor_id,
                device_id,
                class_code,
                subclass,
                prog_if,
                irq_line,
            });
            if func == 0 {
                let header = pci_read32(bus, slot, 0, 0x0C);
                if ((header >> 16) & 0x80) == 0 {
                    break;
                }
            }
        }
    }
}

use alloc::vec::Vec;

use crate::arch::port::{inl, outl};

const PCI_CONFIG_ADDR: u16 = 0xCF8;
const PCI_CONFIG_DATA: u16 = 0xCFC;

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
        match (self.class_code, self.subclass) {
            (0x00, _) => "Unclassified",
            (0x01, 0x01) => "IDE Storage",
            (0x01, 0x06) => "SATA AHCI",
            (0x01, _) => "Mass Storage",
            (0x02, 0x00) => "Ethernet NIC",
            (0x02, _) => "Network",
            (0x03, 0x00) => "VGA Display",
            (0x03, _) => "Display",
            (0x04, _) => "Multimedia",
            (0x06, 0x00) => "Host Bridge",
            (0x06, 0x01) => "ISA Bridge",
            (0x06, 0x04) => "PCI Bridge",
            (0x06, 0x80) => "Bridge",
            (0x06, _) => "System Bridge",
            (0x0C, 0x03) => "USB Host",
            (0x0C, 0x05) => "SMBus",
            _ => "Device",
        }
    }
}

fn pci_read32(bus: u8, slot: u8, func: u8, offset: u8) -> u32 {
    let addr: u32 = 0x8000_0000
        | ((bus as u32) << 16)
        | ((slot as u32) << 11)
        | ((func as u32) << 8)
        | ((offset as u32) & 0xFC);
    unsafe {
        outl(PCI_CONFIG_ADDR, addr);
        inl(PCI_CONFIG_DATA)
    }
}

pub fn scan_bus0() -> Vec<PciDevice> {
    let mut devices = Vec::new();
    for slot in 0..32u8 {
        for func in 0..8u8 {
            let id = pci_read32(0, slot, func, 0x00);
            let vendor_id = (id & 0xFFFF) as u16;
            if vendor_id == 0xFFFF {
                if func == 0 {
                    break;
                }
                continue;
            }
            let device_id = ((id >> 16) & 0xFFFF) as u16;
            let class_reg = pci_read32(0, slot, func, 0x08);
            let class_code = ((class_reg >> 24) & 0xFF) as u8;
            let subclass = ((class_reg >> 16) & 0xFF) as u8;
            devices.push(PciDevice {
                bus: 0,
                slot,
                func,
                vendor_id,
                device_id,
                class_code,
                subclass,
            });
            if func == 0 {
                let header = pci_read32(0, slot, 0, 0x0C);
                if ((header >> 16) & 0x80) == 0 {
                    break;
                }
            }
        }
    }
    devices
}

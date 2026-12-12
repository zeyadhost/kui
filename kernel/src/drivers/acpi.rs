use limine::{memory_map::EntryType, response::MemoryMapResponse};

use crate::mm::{paging, phys_to_virt};

#[path = "aml_inventory.rs"]
mod aml_inventory;
const ACPI_HEADER: usize = 36;

pub(crate) struct Tables {
    pub madt: Option<&'static [u8]>,
    pub fadt: &'static [u8],
    pub dsdt: Option<&'static [u8]>,
}

pub(crate) fn discover(rsdp: u64, memory: &MemoryMapResponse) -> Option<Tables> {
    let base = physical(memory, rsdp, 20, false)?;
    if &base[..8] != b"RSD PTR " || !checksum(base) {
        return None;
    }
    let xsdt = if base[15] >= 2 {
        let extended = physical(memory, rsdp, 36, false)?;
        let length = u32_at(extended, 20)? as usize;
        (36..=4096)
            .contains(&length)
            .then(|| physical(memory, rsdp, length, false))
            .flatten()
            .filter(|bytes| checksum(bytes))
            .and_then(|bytes| u64_at(bytes, 24))
            .filter(|&address| address != 0)
    } else {
        None
    };
    let (root, entry_size) = match xsdt {
        Some(address) => (table(memory, address, b"XSDT")?, 8),
        None => (table(memory, u64::from(u32_at(base, 16)?), b"RSDT")?, 4),
    };
    let find = |signature| {
        root[ACPI_HEADER..]
            .chunks_exact(entry_size)
            .find_map(|entry| {
                let address = if entry_size == 8 {
                    u64_at(entry, 0)?
                } else {
                    u64::from(u32_at(entry, 0)?)
                };
                table(memory, address, signature)
            })
    };
    let fadt = find(b"FACP")?;
    let madt = find(b"APIC");
    let dsdt = fadt_pointer(fadt, 140, 40).and_then(|address| table(memory, address, b"DSDT"));
    let mut inventory = aml_inventory::Inventory::default();
    if let Some(table) = dsdt {
        inventory.scan(table);
    }
    for entry in root[ACPI_HEADER..].chunks_exact(entry_size).take(128) {
        let address = if entry_size == 8 {
            u64_at(entry, 0)?
        } else {
            u64::from(u32_at(entry, 0)?)
        };
        if let Some(ssdt) = table(memory, address, b"SSDT") {
            inventory.scan(ssdt);
        }
    }
    crate::serial_println!(
        "[ACPI] static IDs battery={} adapter={} i2c-hid={}",
        inventory.batteries,
        inventory.ac_adapters,
        inventory.i2c_hid
    );
    Some(Tables { fadt, dsdt, madt })
}

fn table(memory: &MemoryMapResponse, address: u64, signature: &[u8; 4]) -> Option<&'static [u8]> {
    let header = physical(memory, address, ACPI_HEADER, false)?;
    if &header[..4] != signature {
        return None;
    }
    let length = u32_at(header, 4)? as usize;
    if !(ACPI_HEADER..=2 * 1024 * 1024).contains(&length) {
        return None;
    }
    let bytes = physical(memory, address, length, false)?;
    checksum(bytes).then_some(bytes)
}

pub(super) fn physical(
    memory: &MemoryMapResponse,
    address: u64,
    length: usize,
    write: bool,
) -> Option<&'static [u8]> {
    let end = address.checked_add(length as u64)?;
    if address < 4096
        || end > (1 << 52)
        || !memory.entries().iter().any(|entry| {
            matches!(
                entry.entry_type,
                EntryType::ACPI_RECLAIMABLE
                    | EntryType::ACPI_NVS
                    | EntryType::BOOTLOADER_RECLAIMABLE
                    | EntryType::RESERVED
            ) && address >= entry.base
                && end <= entry.base.saturating_add(entry.length)
        })
    {
        return None;
    }
    // Base revision 3 does not guarantee HHDM mappings for firmware tables.
    let cr3 = paging::kernel_cr3();
    let flags = if write { paging::PTE_WRITABLE } else { 0 };
    for page in (address & !4095..end).step_by(4096) {
        if !paging::map_page(cr3, phys_to_virt(page) as u64, page, flags) {
            return None;
        }
    }
    Some(unsafe { core::slice::from_raw_parts(phys_to_virt(address), length) })
}

pub(super) fn fadt_pointer(fadt: &[u8], extended: usize, legacy: usize) -> Option<u64> {
    u64_at(fadt, extended)
        .filter(|&address| address != 0)
        .or_else(|| {
            u32_at(fadt, legacy)
                .map(u64::from)
                .filter(|&address| address != 0)
        })
}

fn checksum(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte)) == 0
}

pub(super) fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

pub(super) fn u64_at(bytes: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        bytes.get(offset..offset + 8)?.try_into().ok()?,
    ))
}

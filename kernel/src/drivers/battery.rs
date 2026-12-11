//! Embedded-controller battery telemetry for the Latitude 5450 firmware profile.
use core::sync::atomic::{AtomicU32, Ordering};
use limine::{memory_map::EntryType, response::MemoryMapResponse};
use spin::Mutex;

use crate::arch::{
    pic_pit,
    port::{inb, inw, outb, outw},
};
use crate::mm::{paging, phys_to_virt};

const ACPI_HEADER: usize = 36;
const PROFILE_SIZE: usize = 557_912;
const PROFILE_FINGERPRINT: u64 = 0x7a77_af9c_f667_4027;
const EC_DATA: u16 = 0x930;
const EC_STATUS: u16 = 0x934;
const EC_OUTPUT_FULL: u8 = 1;
const EC_INPUT_FULL: u8 = 2;

#[derive(Clone, Copy)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

#[derive(Clone, Copy)]
struct EmbeddedController {
    global_lock: u64,
    pm1_control: u16,
}

struct BatteryState {
    controller: Option<EmbeddedController>,
    next_sample: u64,
    reading: Option<Battery>,
}

static STATE: Mutex<BatteryState> = Mutex::new(BatteryState {
    controller: None,
    next_sample: 0,
    reading: None,
});

pub fn init(rsdp: u64, memory: &MemoryMapResponse) {
    let found = discover(rsdp, memory);
    crate::serial_println!(
        "[BATTERY] {}",
        if found.is_some() {
            "Latitude 5450 EC profile matched"
        } else {
            "No supported battery firmware"
        }
    );
    STATE.lock().controller = found;
}

fn discover(rsdp: u64, memory: &MemoryMapResponse) -> Option<EmbeddedController> {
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
    let fadt = root[ACPI_HEADER..]
        .chunks_exact(entry_size)
        .find_map(|entry| {
            let address = if entry_size == 8 {
                u64_at(entry, 0)?
            } else {
                u64::from(u32_at(entry, 0)?)
            };
            table(memory, address, b"FACP")
        })?;
    let dsdt = table(memory, fadt_pointer(fadt, 140, 40)?, b"DSDT")?;
    if !matches_profile(dsdt) {
        return None;
    }
    let facs = fadt_pointer(fadt, 132, 36)?;
    let header = physical(memory, facs, 8, true)?;
    if &header[..4] != b"FACS" || u32_at(header, 4)? < 64 || facs & 3 != 0 {
        return None;
    }
    let pm1_control = u16::try_from(u32_at(fadt, 64)?)
        .ok()
        .filter(|&port| port == 0x1804)?;
    if u32_at(fadt, 68)? != 0 || *fadt.get(89)? < 2 {
        return None;
    }
    let global_lock = facs.checked_add(16)?;
    physical(memory, global_lock, 4, true)?;
    Some(EmbeddedController {
        global_lock,
        pm1_control,
    })
}

fn matches_profile(dsdt: &[u8]) -> bool {
    // The battery register map is firmware specific. Match the DSDT inspected on
    // the Latitude 5450 BIOS 1.24.0 before touching its embedded controller.
    dsdt.len() == PROFILE_SIZE
        && &dsdt[10..24] == b"DELL  Dell Inc"
        && dsdt.iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        }) == PROFILE_FINGERPRINT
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

fn physical(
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

fn fadt_pointer(fadt: &[u8], extended: usize, legacy: usize) -> Option<u64> {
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

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn u64_at(bytes: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        bytes.get(offset..offset + 8)?.try_into().ok()?,
    ))
}

pub fn poll() {
    let mut state = STATE.lock();
    let Some(controller) = state.controller else {
        return;
    };
    let now = pic_pit::uptime_ms();
    if now < state.next_sample {
        return;
    }
    state.next_sample = now.saturating_add(5000);
    let reading = controller.sample();
    if let Some(battery) = reading {
        if state.reading.map(|old| (old.percent, old.charging))
            != Some((battery.percent, battery.charging))
        {
            crate::serial_println!(
                "[BATTERY] {}%{}",
                battery.percent,
                if battery.charging { " charging" } else { "" }
            );
        }
    } else if state.reading.is_some() || now < 5000 {
        crate::serial_println!("[BATTERY] EC sample unavailable");
    }
    state.reading = reading;
}

pub fn reading() -> Option<Battery> {
    STATE.lock().reading
}

impl EmbeddedController {
    fn sample(self) -> Option<Battery> {
        // Respect the ACPI FACS global lock around the same battery-slot selection
        // and EC reads used by the firmware's _STA, _BIX, and _BST methods.
        const PENDING: u32 = 1;
        const OWNED: u32 = 2;
        let lock = unsafe { AtomicU32::from_ptr(phys_to_virt(self.global_lock).cast::<u32>()) };
        let previous = lock.load(Ordering::Relaxed);
        if previous & OWNED != 0 {
            return None;
        }
        lock.compare_exchange(
            previous,
            (previous & !PENDING) | OWNED,
            Ordering::Acquire,
            Ordering::Relaxed,
        )
        .ok()?;
        let result = Self::read_pack();
        let previous = lock.fetch_and(!(PENDING | OWNED), Ordering::Release);
        if previous & PENDING != 0 {
            unsafe {
                outw(
                    self.pm1_control,
                    (inw(self.pm1_control) & !(1 << 13)) | (1 << 2),
                )
            };
        }
        result
    }

    fn read_pack() -> Option<Battery> {
        if ec_read(0x06)? & 2 == 0 {
            return None;
        }
        ec_send(EC_STATUS, 0x81)?;
        ec_send(EC_DATA, 0x03)?;
        ec_send(EC_DATA, 1)?; // Select BAT0 as documented by the matched firmware.
        wait(EC_INPUT_FULL, 0)?;
        let flags = ec_read(0x10)?;
        let remaining = ec_word(0x16)?;
        let full = ec_word(0x1E)?;
        from_capacity(flags, remaining, full)
    }
}

fn from_capacity(flags: u8, remaining: u16, full: u16) -> Option<Battery> {
    if full == 0 || full == u16::MAX || remaining == u16::MAX || flags & !7 != 0 {
        return None;
    }
    let percent = (u32::from(remaining) * 100 / u32::from(full)).min(100) as u8;
    Some(Battery {
        percent,
        charging: flags & 2 != 0,
    })
}

fn ec_word(index: u8) -> Option<u16> {
    Some(u16::from_le_bytes([ec_read(index)?, ec_read(index + 1)?]))
}

fn ec_read(index: u8) -> Option<u8> {
    wait(EC_INPUT_FULL | EC_OUTPUT_FULL, 0)?;
    ec_send(EC_STATUS, 0x80)?;
    ec_send(EC_DATA, index)?;
    wait(EC_OUTPUT_FULL, EC_OUTPUT_FULL)?;
    Some(unsafe { inb(EC_DATA) })
}

fn ec_send(port: u16, byte: u8) -> Option<()> {
    wait(EC_INPUT_FULL, 0)?;
    unsafe { outb(port, byte) };
    Some(())
}

fn wait(mask: u8, expected: u8) -> Option<()> {
    let start = pic_pit::uptime_ms();
    for _ in 0..100_000 {
        let status = unsafe { inb(EC_STATUS) };
        if status == 0xFF || pic_pit::uptime_ms().saturating_sub(start) > 30 {
            return None;
        }
        if status & mask == expected {
            return Some(());
        }
        core::hint::spin_loop();
    }
    None
}

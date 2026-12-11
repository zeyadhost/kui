//! A two-slot journal on the dedicated widget disk.

use alloc::vec::Vec;

use crate::drivers::{
    ata::{WidgetDisk, SECTOR_SIZE},
    pci::PciDevice,
};
use openui_core::widgets::{WidgetRegistry, MAX_WIDGET_SNAPSHOT};

const VOLUME_MAGIC: &[u8] = b"kui-widget-state-v1\n";
const RECORD_MAGIC: &[u8; 8] = b"KUIWGT01";
const PAYLOAD_SECTORS: u32 = 64;
const SLOT_START: [u32; 2] = [1, 1 + 1 + PAYLOAD_SECTORS];
const MIN_SECTORS: u32 = SLOT_START[1] + 1 + PAYLOAD_SECTORS;

pub(super) struct WidgetStore {
    disk: WidgetDisk,
    active_slot: Option<usize>,
    writable: bool,
}

impl WidgetStore {
    pub fn open(devices: &[PciDevice]) -> Result<Option<(Self, WidgetRegistry)>, &'static str> {
        let Some(mut disk) = WidgetDisk::probe(devices) else {
            return Ok(None);
        };
        let mut volume = [0; SECTOR_SIZE];
        disk.read(0, &mut volume)?;
        if !volume.starts_with(VOLUME_MAGIC) || disk.sectors() < MIN_SECTORS {
            return Err("Unrecognized widget disk");
        }

        let mut store = Self {
            disk,
            active_slot: None,
            writable: true,
        };
        let mut current = WidgetRegistry::default();
        for (slot, start) in SLOT_START.into_iter().enumerate() {
            match store.read_slot(start) {
                Ok(Slot::Valid(registry)) if registry.generation() > current.generation() => {
                    current = registry;
                    store.active_slot = Some(slot);
                }
                Ok(Slot::Invalid) => {
                    crate::serial_println!(
                        "[kui] [WIDGET] Ignoring incomplete or corrupt save in slot {}",
                        slot
                    );
                }
                Err(error) => {
                    store.writable = false;
                    crate::serial_println!(
                        "[kui] [WIDGET] Could not read save slot {}: {}",
                        slot,
                        error
                    );
                }
                _ => {}
            }
        }
        Ok(Some((store, current)))
    }

    pub fn save(&mut self, registry: &WidgetRegistry) -> Result<(), &'static str> {
        if !self.writable {
            return Err("Widget disk is read-only after a read error");
        }
        let payload = registry.encode_snapshot();
        if payload.len() > PAYLOAD_SECTORS as usize * SECTOR_SIZE {
            return Err("Widget save exceeds disk slot size");
        }
        let slot = self.active_slot.map_or(0, |slot| 1 - slot);
        let start = SLOT_START[slot];
        for (offset, chunk) in payload.chunks(SECTOR_SIZE).enumerate() {
            let mut sector = [0; SECTOR_SIZE];
            sector[..chunk.len()].copy_from_slice(chunk);
            self.disk.write(start + 1 + offset as u32, &sector)?;
        }
        self.disk.flush()?;

        // Publish the header only after the inactive slot's payload is durable.
        let mut header = [0; SECTOR_SIZE];
        header[..8].copy_from_slice(RECORD_MAGIC);
        header[8..12].copy_from_slice(&registry.generation().to_le_bytes());
        header[12..16].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        let checksum = crc32(&header[..16], &payload);
        header[16..20].copy_from_slice(&checksum.to_le_bytes());
        self.disk.write(start, &header)?;
        self.disk.flush()?;
        self.active_slot = Some(slot);
        Ok(())
    }

    fn read_slot(&mut self, start: u32) -> Result<Slot, &'static str> {
        let mut sector = [0; SECTOR_SIZE];
        self.disk.read(start, &mut sector)?;
        if sector.iter().all(|&byte| byte == 0) {
            return Ok(Slot::Empty);
        }
        if !sector.starts_with(RECORD_MAGIC) {
            return Ok(Slot::Invalid);
        }
        let mut header = [0; 16];
        header.copy_from_slice(&sector[..16]);
        let generation = u32::from_le_bytes(header[8..12].try_into().unwrap());
        let len = u32::from_le_bytes(header[12..16].try_into().unwrap()) as usize;
        let checksum = u32::from_le_bytes(sector[16..20].try_into().unwrap());
        if generation == 0 || !(1..=MAX_WIDGET_SNAPSHOT).contains(&len) {
            return Ok(Slot::Invalid);
        }

        let mut payload = Vec::with_capacity(len);
        for offset in 0..len.div_ceil(SECTOR_SIZE) {
            self.disk.read(start + 1 + offset as u32, &mut sector)?;
            let remaining = len - payload.len();
            payload.extend_from_slice(&sector[..remaining.min(SECTOR_SIZE)]);
        }
        if crc32(&header, &payload) == checksum {
            if let Some(registry) = WidgetRegistry::decode_snapshot(&payload) {
                if registry.generation() == generation {
                    return Ok(Slot::Valid(registry));
                }
            }
        }
        Ok(Slot::Invalid)
    }
}

enum Slot {
    Empty,
    Invalid,
    Valid(WidgetRegistry),
}

fn crc32(header: &[u8], payload: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in header.iter().chain(payload) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

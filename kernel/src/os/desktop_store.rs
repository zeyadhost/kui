//! Independent two-slot journals for widgets, desktop themes, and installed apps.

use alloc::vec::Vec;
use openui_core::apps::{AppRegistry, MAX_APP_SNAPSHOT};

use crate::drivers::{
    ata::{WidgetDisk, SECTOR_SIZE},
    pci::PciDevice,
};
use openui_core::themes::{ThemeHistory, MAX_THEME_SNAPSHOT};
use openui_core::widgets::{WidgetRegistry, MAX_WIDGET_SNAPSHOT};

const VOLUME_MAGIC: &[u8] = b"kui-widget-state-v1\n";
const WIDGET_LAYOUT: Layout = Layout {
    name: "WIDGET",
    magic: b"KUIWGT01",
    slots: [1, 66],
    min_sectors: 131,
    max_payload: MAX_WIDGET_SNAPSHOT,
};
const THEME_LAYOUT: Layout = Layout {
    name: "THEME",
    magic: b"KUITHE01",
    slots: [131, 133],
    min_sectors: 135,
    max_payload: MAX_THEME_SNAPSHOT,
};
const APP_LAYOUT: Layout = Layout {
    name: "APP",
    magic: b"KUIAPP01",
    slots: [135, 195],
    min_sectors: 255,
    max_payload: MAX_APP_SNAPSHOT,
};
const _: () = assert!(MAX_WIDGET_SNAPSHOT <= 64 * SECTOR_SIZE
    && MAX_THEME_SNAPSHOT <= SECTOR_SIZE
    && MAX_APP_SNAPSHOT <= 59 * SECTOR_SIZE);

pub(super) struct DesktopStore {
    disk: WidgetDisk,
    widgets: Journal,
    themes: Option<Journal>,
    apps: Option<Journal>,
}

impl DesktopStore {
    pub fn open(
        devices: &[PciDevice],
    ) -> Result<Option<(Self, WidgetRegistry, ThemeHistory, AppRegistry)>, &'static str> {
        let Some(mut disk) = WidgetDisk::probe(devices) else {
            return Ok(None);
        };
        let mut volume = [0; SECTOR_SIZE];
        disk.read(0, &mut volume)?;
        if !volume.starts_with(VOLUME_MAGIC) || disk.sectors() < WIDGET_LAYOUT.min_sectors {
            return Err("Unrecognized desktop state disk");
        }

        let (widgets, registry) =
            Journal::load(&mut disk, WIDGET_LAYOUT, WidgetRegistry::decode_snapshot);
        let (themes, history) = if disk.sectors() >= THEME_LAYOUT.min_sectors {
            let (journal, history) =
                Journal::load(&mut disk, THEME_LAYOUT, ThemeHistory::decode_snapshot);
            (Some(journal), history)
        } else {
            (None, ThemeHistory::default())
        };
        let (apps, installed) = if disk.sectors() >= APP_LAYOUT.min_sectors {
            let (journal, installed) =
                Journal::load(&mut disk, APP_LAYOUT, AppRegistry::decode_snapshot);
            (Some(journal), installed)
        } else {
            (None, AppRegistry::default())
        };
        Ok(Some((
            Self {
                disk,
                widgets,
                themes,
                apps,
            },
            registry,
            history,
            installed,
        )))
    }

    pub fn save_widgets(&mut self, registry: &WidgetRegistry) -> Result<(), &'static str> {
        self.widgets.save(
            &mut self.disk,
            registry.generation(),
            &registry.encode_snapshot(),
        )
    }

    pub fn save_theme(&mut self, history: &ThemeHistory) -> Result<(), &'static str> {
        self.themes
            .as_mut()
            .ok_or("Desktop state disk is too small for themes")?
            .save(
                &mut self.disk,
                history.generation(),
                &history.encode_snapshot(),
            )
    }

    pub fn save_apps(&mut self, registry: &AppRegistry) -> Result<(), &'static str> {
        self.apps
            .as_mut()
            .ok_or("Desktop state disk is too small for apps")?
            .save(&mut self.disk, registry.generation(), &registry.encode_snapshot())
    }
}

struct Layout {
    name: &'static str,
    magic: &'static [u8; 8],
    slots: [u32; 2],
    min_sectors: u32,
    max_payload: usize,
}

struct Journal {
    layout: Layout,
    active_slot: Option<usize>,
    writable: bool,
}

impl Journal {
    fn load<T: Default>(
        disk: &mut WidgetDisk,
        layout: Layout,
        decode: fn(&[u8]) -> Option<T>,
    ) -> (Self, T) {
        let mut journal = Self {
            layout,
            active_slot: None,
            writable: true,
        };
        let mut current = T::default();
        let mut generation = 0;
        for (slot, start) in journal.layout.slots.into_iter().enumerate() {
            match journal.read_slot(disk, start, decode) {
                Ok(Slot::Valid(saved, value)) if saved > generation => {
                    current = value;
                    generation = saved;
                    journal.active_slot = Some(slot);
                }
                Ok(Slot::Invalid) => {
                    crate::serial_println!(
                        "[kui] [{}] Ignoring incomplete or corrupt save in slot {}",
                        journal.layout.name,
                        slot
                    );
                }
                Err(error) => {
                    journal.writable = false;
                    crate::serial_println!(
                        "[kui] [{}] Could not read save slot {}: {}",
                        journal.layout.name,
                        slot,
                        error
                    );
                }
                _ => {}
            }
        }
        (journal, current)
    }

    fn save(
        &mut self,
        disk: &mut WidgetDisk,
        generation: u32,
        payload: &[u8],
    ) -> Result<(), &'static str> {
        if !self.writable {
            return Err("Journal is read-only after a disk read error");
        }
        if payload.len() > self.layout.max_payload {
            return Err("Save exceeds disk slot size");
        }
        let slot = self.active_slot.map_or(0, |slot| 1 - slot);
        let start = self.layout.slots[slot];
        for (offset, chunk) in payload.chunks(SECTOR_SIZE).enumerate() {
            let mut sector = [0; SECTOR_SIZE];
            sector[..chunk.len()].copy_from_slice(chunk);
            disk.write(start + 1 + offset as u32, &sector)?;
        }
        disk.flush()?;

        // Publish the header only after the inactive slot's payload is durable.
        let mut header = [0; SECTOR_SIZE];
        header[..8].copy_from_slice(self.layout.magic);
        header[8..12].copy_from_slice(&generation.to_le_bytes());
        header[12..16].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        let checksum = crc32(&header[..16], payload);
        header[16..20].copy_from_slice(&checksum.to_le_bytes());
        disk.write(start, &header)?;
        disk.flush()?;
        self.active_slot = Some(slot);
        Ok(())
    }

    fn read_slot<T>(
        &self,
        disk: &mut WidgetDisk,
        start: u32,
        decode: fn(&[u8]) -> Option<T>,
    ) -> Result<Slot<T>, &'static str> {
        let mut sector = [0; SECTOR_SIZE];
        disk.read(start, &mut sector)?;
        if sector.iter().all(|&byte| byte == 0) {
            return Ok(Slot::Empty);
        }
        if !sector.starts_with(self.layout.magic) {
            return Ok(Slot::Invalid);
        }
        let mut header = [0; 16];
        header.copy_from_slice(&sector[..16]);
        let generation = u32::from_le_bytes(header[8..12].try_into().unwrap());
        let len = u32::from_le_bytes(header[12..16].try_into().unwrap()) as usize;
        let checksum = u32::from_le_bytes(sector[16..20].try_into().unwrap());
        if generation == 0 || !(4..=self.layout.max_payload).contains(&len) {
            return Ok(Slot::Invalid);
        }

        let mut payload = Vec::with_capacity(len);
        for offset in 0..len.div_ceil(SECTOR_SIZE) {
            disk.read(start + 1 + offset as u32, &mut sector)?;
            let remaining = len - payload.len();
            payload.extend_from_slice(&sector[..remaining.min(SECTOR_SIZE)]);
        }
        if crc32(&header, &payload) == checksum && payload[..4] == header[8..12] {
            if let Some(value) = decode(&payload) {
                return Ok(Slot::Valid(generation, value));
            }
        }
        Ok(Slot::Invalid)
    }
}

enum Slot<T> {
    Empty,
    Invalid,
    Valid(u32, T),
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
